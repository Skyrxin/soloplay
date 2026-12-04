//! Minimal Spotify Web API client: token refresh, 429 backoff, pagination.

use crate::auth::{self, Tokens};
use anyhow::{Context, Result};
use futures_util::{StreamExt, stream};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

const BASE: &str = "https://api.spotify.com/v1/";
const PAGE: usize = 50;
const PARALLEL_PAGES: usize = 4;

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Spotify API {}: {}", self.status, self.message)
    }
}
impl std::error::Error for ApiError {}

/// Status code of an API error, if `e` is one.
pub fn status_of(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<ApiError>().map(|a| a.status)
}

#[derive(Clone)]
pub struct WebApi {
    http: reqwest::Client,
    tokens: Arc<Mutex<Tokens>>,
}

impl WebApi {
    /// Uses the saved login for `client_id` (refreshing it if needed).
    pub async fn connect(client_id: &str) -> Result<Self> {
        let t = auth::valid_tokens(client_id).await?;
        Ok(Self {
            http: reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?,
            tokens: Arc::new(Mutex::new(t)),
        })
    }

    async fn token(&self, force_refresh: bool) -> Result<String> {
        let mut t = self.tokens.lock().await;
        if force_refresh || t.expired() {
            *t = auth::refresh(&t).await.context("refreshing Spotify login")?;
            auth::save(&t)?;
        }
        Ok(t.access_token.clone())
    }

    fn url(path: &str) -> String {
        if path.starts_with("https://") { path.to_owned() } else { format!("{BASE}{path}") }
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let url = Self::url(path);
        let mut refreshed = false;
        let mut retries = 0;
        loop {
            let tok = self.token(false).await?;
            let mut req = self.http.request(method.clone(), &url).bearer_auth(tok);
            if let Some(b) = body {
                req = req.json(b);
            } else if method != reqwest::Method::GET {
                req = req.header("Content-Length", "0");
            }
            let resp = req.send().await?;
            let status = resp.status().as_u16();
            match status {
                200..=299 => {
                    let text = resp.text().await?;
                    return Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text)? });
                }
                401 if !refreshed => {
                    refreshed = true;
                    self.token(true).await?;
                }
                429 | 502 | 503 if retries < 3 => {
                    retries += 1;
                    let wait = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                        .unwrap_or(retries as u64);
                    tracing::warn!("{status} on {path}, retrying in {wait}s");
                    tokio::time::sleep(Duration::from_secs(wait.min(30))).await;
                }
                _ => {
                    let body: Value = resp.json().await.unwrap_or(Value::Null);
                    let message = body["error"]["message"].as_str().unwrap_or("request failed").to_owned();
                    return Err(ApiError { status, message }.into());
                }
            }
        }
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.send(reqwest::Method::GET, path, None).await
    }

    pub async fn put(&self, path: &str, body: Option<&Value>) -> Result<Value> {
        self.send(reqwest::Method::PUT, path, body).await
    }

    /// Fetch every item of an offset-paginated endpoint. `path` must not
    /// contain limit/offset. Pages after the first are fetched in parallel,
    /// and the result keeps Spotify's order.
    pub async fn all_pages(&self, path: &str) -> Result<Vec<Value>> {
        self.all_pages_by(path, PAGE).await
    }

    /// Like [`all_pages`] with a custom page size (some endpoints cap it
    /// lower for new apps).
    pub async fn all_pages_by(&self, path: &str, page: usize) -> Result<Vec<Value>> {
        let sep = if path.contains('?') { '&' } else { '?' };
        let first = self.get(&format!("{path}{sep}limit={page}&offset=0")).await?;
        let total = first["total"].as_u64().unwrap_or(0) as usize;
        let mut items = first["items"].as_array().cloned().unwrap_or_default();
        if total > page {
            let offsets: Vec<usize> = (page..total).step_by(page).collect();
            let pages: Vec<Result<Value>> = stream::iter(offsets)
                .map(|off| {
                    let me = self.clone();
                    let url = format!("{path}{sep}limit={page}&offset={off}");
                    async move { me.get(&url).await }
                })
                .buffered(PARALLEL_PAGES)
                .collect()
                .await;
            for p in pages {
                items.extend(p?["items"].as_array().cloned().unwrap_or_default());
            }
        }
        Ok(items)
    }

    /// Cursor-paginated endpoints (followed artists).
    pub async fn all_cursor(&self, path: &str, key: &str) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        let mut next = Some(format!("{path}&limit={PAGE}"));
        while let Some(url) = next.take() {
            let v = self.get(&url).await?;
            let page = &v[key];
            items.extend(page["items"].as_array().cloned().unwrap_or_default());
            next = page["next"].as_str().map(str::to_owned);
        }
        Ok(items)
    }
}
