//! Outbound HTTP for Feeds and pages.

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};

const MAX_BODY_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone)]
pub struct Fetcher {
    client: reqwest::Client,
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("could not reach {url}: {reason}")]
    Unreachable { url: String, reason: String },
    #[error("{url} responded with HTTP {status}")]
    Status { url: String, status: u16 },
    #[error("{url} is larger than {MAX_BODY_BYTES} bytes")]
    TooLarge { url: String },
}

/// HTTP cache validators from a previous response, for conditional GET.
#[derive(Debug, Clone, Default)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

pub struct Fetched {
    /// URL after redirects.
    pub url: String,
    pub body: Vec<u8>,
    pub validators: Validators,
    pub content_type: Option<String>,
}

pub enum Conditional {
    NotModified,
    Modified(Fetched),
}

impl Fetcher {
    pub fn new(timeout: Duration) -> Fetcher {
        let client = reqwest::Client::builder()
            .user_agent(concat!("rss-reader/", env!("CARGO_PKG_VERSION")))
            .timeout(timeout)
            .build()
            .expect("HTTP client builds");
        Fetcher { client }
    }

    pub async fn get(&self, url: &str) -> Result<Fetched, FetchError> {
        match self.get_conditional(url, &Validators::default()).await? {
            Conditional::Modified(fetched) => Ok(fetched),
            Conditional::NotModified => Err(FetchError::Status {
                url: url.to_owned(),
                status: 304,
            }),
        }
    }

    /// GET `url`, letting the server answer "not modified" when `validators`
    /// still match.
    pub async fn get_conditional(
        &self,
        url: &str,
        validators: &Validators,
    ) -> Result<Conditional, FetchError> {
        let unreachable = |e: reqwest::Error| FetchError::Unreachable {
            url: url.to_owned(),
            reason: e.without_url().to_string(),
        };
        let mut req = self.client.get(url);
        if let Some(etag) = &validators.etag {
            req = req.header(IF_NONE_MATCH, etag);
        }
        if let Some(last_modified) = &validators.last_modified {
            req = req.header(IF_MODIFIED_SINCE, last_modified);
        }
        let mut res = req.send().await.map_err(unreachable)?;
        if res.status() == StatusCode::NOT_MODIFIED {
            return Ok(Conditional::NotModified);
        }
        if !res.status().is_success() {
            return Err(FetchError::Status {
                url: url.to_owned(),
                status: res.status().as_u16(),
            });
        }
        let header = |name| {
            res.headers()
                .get(name)
                .and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok())
                .map(str::to_owned)
        };
        let validators = Validators {
            etag: header(ETAG),
            last_modified: header(LAST_MODIFIED),
        };
        let content_type = header(reqwest::header::CONTENT_TYPE);
        let final_url = res.url().to_string();
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(unreachable)? {
            if body.len() + chunk.len() > MAX_BODY_BYTES {
                return Err(FetchError::TooLarge {
                    url: url.to_owned(),
                });
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Conditional::Modified(Fetched {
            url: final_url,
            body,
            validators,
            content_type,
        }))
    }
}
