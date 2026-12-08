//! Authenticated REST transport for the paper review project.
use crate::{ApiError, Result, Settings, StatusCode};
use reqwest::{Client, Method};
use serde_json::Value;
use url::Url;

const DOWN: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_review_service_unavailable",
);
pub(crate) const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "paper_revision_changed");

pub(crate) struct Gerrit {
    base: Url,
    pub(crate) project: String,
    user: String,
    password: String,
}

impl Gerrit {
    pub(crate) fn configured(env: &Settings) -> std::result::Result<Option<Self>, &'static str> {
        let names = [
            "GERRIT_URL",
            "GERRIT_PROJECT",
            "GERRIT_USER",
            "GERRIT_PASSWORD",
        ];
        if !names.iter().any(|name| env.contains_key(*name)) {
            return Ok(None);
        }
        let [Some(url), Some(project), Some(user), Some(password)] =
            names.map(|name| env.get(name).filter(|v| !v.is_empty()))
        else {
            return Err("paper_review_settings");
        };
        let base = crate::identity::endpoint(url, true).map_err(|_| "paper_review_settings")?;
        Ok(Some(Self {
            base,
            project: project.clone(),
            user: user.clone(),
            password: password.clone(),
        }))
    }

    pub(crate) async fn initial_revision(&self, http: &Client) -> Result<String> {
        let head = self
            .project_request(http, Method::GET, &["HEAD"], None)
            .await?;
        let head = head.as_str().ok_or(DOWN)?;
        let branch = self
            .project_request(http, Method::GET, &["branches", head], None)
            .await?;
        Self::revision(&branch["revision"]).map(str::to_owned)
    }

    pub(crate) fn revision(value: &Value) -> Result<&str> {
        value
            .as_str()
            .filter(|sha| {
                sha.len() == 40
                    && sha
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            })
            .ok_or(DOWN)
    }

    pub(crate) async fn project_request(
        &self,
        http: &Client,
        method: Method,
        segments: &[&str],
        body: Option<&Value>,
    ) -> Result<Value> {
        let mut path = vec!["projects", &self.project];
        path.extend_from_slice(segments);
        self.request(http, method, &path, &[], body).await
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| DOWN)?
            .pop_if_empty()
            .push("a")
            .extend(segments);
        Ok(url)
    }
    pub(crate) async fn file(&self, http: &Client, segments: &[&str]) -> Result<String> {
        let response = http
            .get(self.endpoint(segments)?)
            .basic_auth(&self.user, Some(&self.password))
            .send()
            .await
            .map_err(|_| DOWN)?;
        if !response.status().is_success() {
            return Err(DOWN);
        }
        response.text().await.map_err(|_| DOWN)
    }
    pub(crate) async fn request(
        &self,
        http: &Client,
        method: Method,
        segments: &[&str],
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let mut req = http
            .request(method, self.endpoint(segments)?)
            .basic_auth(&self.user, Some(&self.password))
            .query(query);
        if let Some(input) = body {
            req = req.json(input);
        }
        let result = req.send().await.map_err(|_| DOWN)?;
        match result.status() {
            StatusCode::NOT_FOUND => Err(ApiError(
                StatusCode::NOT_FOUND,
                "paper_review_resource_missing",
            )),
            StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED => Err(CONFLICT),
            StatusCode::NO_CONTENT => Ok(Value::Null),
            status if status.is_success() => {
                let bytes = result.bytes().await.map_err(|_| DOWN)?;
                serde_json::from_slice(bytes.strip_prefix(b")]}'\n").ok_or(DOWN)?).map_err(|_| DOWN)
            }
            _ => Err(DOWN),
        }
    }
}
