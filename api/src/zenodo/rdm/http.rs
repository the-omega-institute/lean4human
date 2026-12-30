use super::*;
use reqwest::{blocking, header, redirect::Policy, Method};
use std::io;
use std::time::Duration;

/// reqwest stops reading at Content-Length. Verify EOF and SHA-256 before
/// returning the last bytes, even if the caller never requests another read.
pub(super) struct Checked {
    stream: Reader,
    size: usize,
    read: usize,
    sha256: String,
    digest: ring::digest::Context,
}
impl Checked {
    // verus-boundary 16886bd461cc8e235f62edeab314da11ce1e6fed795ce54760729f000318b396 Wrap an HTTP reader with a fresh ring SHA-256 context.
    pub(super) fn new(stream: Reader, file: &Original) -> Self {
        Self {
            stream,
            size: file.size,
            read: 0,
            sha256: file.sha256.clone(),
            digest: ring::digest::Context::new(&ring::digest::SHA256),
        }
    }
}
impl Read for Checked {
    // verus-boundary 587b266449f403c5307fc7c2e82a8df2d02ce999556359f899b2a775f4291791 Feed bounded HTTP reads to ring and apply asset_integrity to EOF, size and digest before releasing the last bytes.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = (self.size - self.read).min(buf.len()).min(8192);
        if limit == 0 {
            return Ok(0);
        }
        let n = self.stream.read(&mut buf[..limit])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.digest.update(&buf[..n]);
        let next = self.read + n;
        if next == self.size {
            let eof = matches!(self.stream.read(&mut [0; 1]), Ok(0));
            if !crate::repository_policy::asset_integrity(
                next,
                self.size,
                eof && encode(self.digest.clone().finish()) == self.sha256,
            ) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        self.read = next;
        Ok(n)
    }
}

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
    // verus-boundary 2f69520c5a532e4c921490d708d4f39339c76cd1a2d1ca90e9c6a9f668ea2f1e Construct a sensitive bearer header and blocking HTTPS-only client without proxies, redirects or automatic retries.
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
            .tls_backend_preconfigured(crate::outbound_tls())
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
    // verus-boundary c4392bca73a96b7a05423138b9318272aa6da1a93534a5b5f1c91ba5c5237874 Build a fixed-origin RDM request using a sized file stream or a JSON message.
    pub(super) fn build(
        &self,
        method: &str,
        path: &str,
        body: Payload<'_>,
    ) -> Result<blocking::Request> {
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
        let req = self
            .http
            .request(method.clone(), format!("{}{path}", self.base))
            .header(header::AUTHORIZATION, self.bearer.clone())
            .header(header::ACCEPT, accept);
        let req = match body {
            Payload::Json([]) => req,
            Payload::Json(json) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(json.to_vec()),
            Payload::File(reader) => {
                let size = reader.size as u64;
                req.header(header::CONTENT_TYPE, "application/octet-stream")
                    .header(header::CONTENT_LENGTH, size)
                    .body(blocking::Body::sized(reader, size))
            }
        };
        req.build()
            .map_err(|_| Error::Invalid("invalid RDM request"))
    }

    #[cfg(test)]
    fn execute(
        &self,
        request: blocking::Request,
        _: &'static str,
        limit: usize,
    ) -> Result<blocking::Response> {
        tests::intercept(request, limit)
    }
    #[cfg(not(test))]
    // verus-boundary d82e7bc37100b42f1ab011783961da0a0e4272d2d300c6c39dd0457bb8925237 Send a blocking request and observe only its stage, duration and status.
    fn execute(
        &self,
        request: blocking::Request,
        stage: &'static str,
        _: usize,
    ) -> Result<blocking::Response> {
        let now = std::time::Instant::now();
        let result = self.http.execute(request);
        super::super::observe_http(stage, now, result.as_ref().map(blocking::Response::status));
        result.map_err(|_| Error::Retryable("RDM transport failed"))
    }
}

// verus-boundary 8035a6017928a10c30ef66e20b98b080f5de745d600e2ce33096ab554048540a Check the full HTTP representation headers before exposing the response as a reader.
fn file_response(response: blocking::Response, size: usize) -> Result<Reader> {
    let length = response.content_length();
    ensure(
        crate::repository_policy::archive_response(
            response.status().as_u16(),
            response.headers().contains_key(header::CONTENT_RANGE),
            length.is_some(),
            length.unwrap_or_default(),
            size as u64,
        ),
        "unexpected file response",
    )?;
    Ok(Box::new(response))
}

impl Transport for Client {
    // verus-boundary b908b58b16b9455fb6e21e3306abfc55714da5930f3689fdef11894325244a9c Open the site-bound CDN object with an anonymous GET and no redirects.
    fn source(&mut self, file: &Original) -> Result<Reader> {
        // The application constructs the URL from the authenticated site
        // binding and asset digest. Do not use the authenticated RDM builder.
        let get = self
            .http
            .get(&file.url)
            .header(header::ACCEPT_ENCODING, "identity")
            .build()
            .map_err(|_| Error::Invalid("invalid origin URL"))?;
        let response = self.execute(get, "archive_source", file.size)?;
        file_response(response, file.size)
    }

    // verus-boundary af28956b7e7ead637b6d94c73289897d5a92c187a24e5ae5cbdede1cd31209c7 Execute an RDM request and map wire statuses using zenodo_rejected before exposing the response stream.
    fn send(
        &mut self,
        method: &str,
        path: &str,
        body: Payload<'_>,
        limit: usize,
    ) -> Result<Reader> {
        let request = self.build(method, path, body)?;
        let stage = match method {
            "GET" => "archive_read",
            "PUT" if path.ends_with("/content") => "archive_upload",
            "POST" if path.ends_with("/actions/publish") => "archive_publish",
            _ => "archive_write",
        };
        let mut response = self.execute(request, stage, limit)?;
        if response.status() == reqwest::StatusCode::FOUND && method == "GET" {
            let get = offload(method, path, response.headers())
                .ok_or(Error::Read("unexpected redirect", 302))?;
            response = self.execute(get, "archive_gateway", limit)?;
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
        if method == "GET" && path.ends_with("/content") {
            return file_response(response, limit);
        }
        Ok(Box::new(response))
    }
}
