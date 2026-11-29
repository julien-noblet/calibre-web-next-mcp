use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_DISPOSITION, CONTENT_TYPE};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex, RwLock};
use url::Url;

use crate::clients::{
    ClientError, DownloadedFile, join_path, parse_base_url, parse_content_disposition_filename,
    truncate_body,
};
use crate::config::non_empty;

const SERVICE_NAME: &str = "Shelfmark";
const API_KEY_HEADER: &str = "X-Api-Key";

/// Configuration for [`ShelfmarkClient`].
#[derive(Clone)]
pub struct ShelfmarkConfig {
    pub base_url: Url,
    pub api_key: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub timeout: Duration,
}

impl ShelfmarkConfig {
    /// Parses and validates a Shelfmark configuration from raw values.
    pub fn new(
        raw_base_url: &str,
        api_key: Option<String>,
        username: Option<String>,
        password: Option<String>,
        timeout: Duration,
    ) -> Result<Self, ClientError> {
        let base_url = parse_base_url(SERVICE_NAME, raw_base_url)?;
        Ok(Self {
            base_url,
            api_key: non_empty(api_key.as_deref()).map(str::to_owned),
            username: non_empty(username.as_deref()).map(str::to_owned),
            password: non_empty(password.as_deref()).map(str::to_owned),
            timeout,
        })
    }
}

impl fmt::Debug for ShelfmarkConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShelfmarkConfig")
            .field("base_url", &self.base_url.as_str())
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Structured health check result for Shelfmark (verified via `GET /api/status`).
#[derive(Debug, Clone, Serialize)]
pub struct ShelfmarkHealthStatus {
    pub healthy: bool,
    pub base_url: String,
    pub auth_mode: &'static str,
    pub queue_counts: BTreeMap<String, usize>,
}

#[derive(Clone)]
enum AuthMode {
    ApiKey(String),
    Session { username: String, password: String },
    None,
}

impl AuthMode {
    fn label(&self) -> &'static str {
        match self {
            Self::ApiKey(_) => "api_key",
            Self::Session { .. } => "session",
            Self::None => "none",
        }
    }
}

#[derive(Default)]
struct SessionState {
    authenticated: bool,
    generation: u64,
}

struct ShelfmarkInner {
    http: reqwest::Client,
    base_url: Url,
    auth_mode: AuthMode,
    session: RwLock<SessionState>,
    auth_lock: Mutex<()>,
}

/// Async HTTP client for Shelfmark (`/api/*`).
///
/// Prefers `SHELFMARK_API_KEY` (`Authorization: Bearer` + `X-Api-Key`), falling
/// back to cookie-based session login (`POST /api/auth/login`) when configured,
/// or unauthenticated requests when `AUTH_METHOD=none`.
#[derive(Clone)]
pub struct ShelfmarkClient {
    inner: Arc<ShelfmarkInner>,
}

impl fmt::Debug for ShelfmarkClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShelfmarkClient")
            .field("base_url", &self.inner.base_url.as_str())
            .field("auth_mode", &self.inner.auth_mode.label())
            .finish()
    }
}

impl ShelfmarkClient {
    /// Creates a new [`ShelfmarkClient`].
    pub fn new(config: ShelfmarkConfig) -> Result<Self, ClientError> {
        let auth_mode = if let Some(key) = config.api_key {
            AuthMode::ApiKey(key)
        } else if let (Some(username), Some(password)) = (config.username, config.password) {
            AuthMode::Session { username, password }
        } else {
            AuthMode::None
        };

        // API key mode ignores cookies per docs/api-coverage.md; enable cookie store
        // only when using session fallback.
        let use_cookies = matches!(auth_mode, AuthMode::Session { .. });
        let http = reqwest::Client::builder()
            .cookie_store(use_cookies)
            .timeout(config.timeout)
            .build()?;

        Ok(Self {
            inner: Arc::new(ShelfmarkInner {
                http,
                base_url: config.base_url,
                auth_mode,
                session: RwLock::new(SessionState::default()),
                auth_lock: Mutex::new(()),
            }),
        })
    }

    /// Returns the configured base URL.
    #[must_use]
    pub fn base_url(&self) -> &str {
        self.inner.base_url.as_str()
    }

    /// Returns a human-readable label for the configured auth mode.
    #[must_use]
    pub fn auth_mode_label(&self) -> &'static str {
        self.inner.auth_mode.label()
    }

    /// Performs a `GET` request and deserializes the JSON response.
    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self.send_with_retry(|client| client.get(&url)).await?;
        parse_json(resp).await
    }

    /// Performs a `GET` request with query parameters and deserializes the JSON response.
    pub async fn get_json_query<T: DeserializeOwned, Q: Serialize + ?Sized>(
        &self,
        path: &str,
        query: &Q,
    ) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(|client| client.get(&url).query(query))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `POST` request with a JSON body and deserializes the JSON response.
    pub async fn post_json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(|client| client.post(&url).json(body))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `POST` request without a body and deserializes the JSON response.
    pub async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self.send_with_retry(|client| client.post(&url)).await?;
        parse_json(resp).await
    }

    /// Performs a `PUT` request with a JSON body and deserializes the JSON response.
    pub async fn put_json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(|client| client.put(&url).json(body))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `DELETE` request and deserializes the JSON response.
    pub async fn delete_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self.send_with_retry(|client| client.delete(&url)).await?;
        parse_json(resp).await
    }

    /// Downloads raw bytes from a binary endpoint (e.g., `/api/localdownload` or `/api/covers/<id>`).
    pub async fn download_bytes(&self, path: &str) -> Result<DownloadedFile, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self.send_with_retry(|client| client.get(&url)).await?;

        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let filename = resp
            .headers()
            .get(CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_disposition_filename);
        let bytes = resp.bytes().await?;

        Ok(DownloadedFile {
            bytes,
            content_type,
            filename,
        })
    }

    /// Checks Shelfmark connectivity and authentication using `GET /api/status`
    /// (not `/api/auth/check`, which ignores API keys).
    pub async fn health_check(&self) -> Result<ShelfmarkHealthStatus, ClientError> {
        let status_payload: serde_json::Value = self.get_json("/api/status").await?;
        let queue_counts = summarize_status_buckets(&status_payload);

        Ok(ShelfmarkHealthStatus {
            healthy: true,
            base_url: self.inner.base_url.to_string(),
            auth_mode: self.inner.auth_mode.label(),
            queue_counts,
        })
    }

    async fn ensure_authenticated(
        &self,
        failed_generation: Option<u64>,
    ) -> Result<u64, ClientError> {
        let (username, password) = match &self.inner.auth_mode {
            AuthMode::Session { username, password } => (username.as_str(), password.as_str()),
            AuthMode::ApiKey(_) | AuthMode::None => return Ok(0),
        };

        {
            let state = self.inner.session.read().await;
            if is_session_fresh(&state, failed_generation) {
                return Ok(state.generation);
            }
        }

        let _guard = self.inner.auth_lock.lock().await;

        {
            let state = self.inner.session.read().await;
            if is_session_fresh(&state, failed_generation) {
                return Ok(state.generation);
            }
        }

        tracing::debug!(base_url = %self.inner.base_url, "authenticating Shelfmark session");

        let login_url = join_path(&self.inner.base_url, "/api/auth/login");
        let resp = self
            .inner
            .http
            .post(&login_url)
            .json(&serde_json::json!({
                "username": username,
                "password": password,
                "remember_me": true,
            }))
            .send()
            .await?;

        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            let body = truncate_body(&resp.text().await.unwrap_or_default());
            return Err(ClientError::Auth {
                service: SERVICE_NAME,
                message: format!("login rejected (HTTP {status}): {body}"),
            });
        }
        if !status.is_success() {
            let body = truncate_body(&resp.text().await.unwrap_or_default());
            return Err(ClientError::Api {
                service: SERVICE_NAME,
                status,
                body,
            });
        }

        let mut state = self.inner.session.write().await;
        state.authenticated = true;
        state.generation += 1;
        Ok(state.generation)
    }

    async fn send_with_retry<F>(&self, mut build_req: F) -> Result<Response, ClientError>
    where
        F: FnMut(&reqwest::Client) -> RequestBuilder,
    {
        let mut failed_generation: Option<u64> = None;

        for attempt in 0..2 {
            let generation = self.ensure_authenticated(failed_generation).await?;

            let mut req = build_req(&self.inner.http);
            if let AuthMode::ApiKey(ref key) = self.inner.auth_mode {
                req = req
                    .header(AUTHORIZATION, format!("Bearer {key}"))
                    .header(API_KEY_HEADER, key);
            }

            let resp = req.send().await?;
            let status = resp.status();

            if status.is_success() {
                return Ok(resp);
            }

            if status == StatusCode::TOO_MANY_REQUESTS {
                let body = truncate_body(&resp.text().await.unwrap_or_default());
                return Err(ClientError::RateLimited {
                    service: SERVICE_NAME,
                    message: body,
                });
            }

            let body_text = resp.text().await.unwrap_or_default();
            if attempt == 0
                && status == StatusCode::UNAUTHORIZED
                && matches!(self.inner.auth_mode, AuthMode::Session { .. })
            {
                tracing::debug!(
                    generation,
                    "Shelfmark session expired; re-authenticating once"
                );
                failed_generation = Some(generation);
                continue;
            }

            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                return Err(ClientError::Auth {
                    service: SERVICE_NAME,
                    message: format!("HTTP {status}: {}", truncate_body(&body_text)),
                });
            }

            return Err(ClientError::Api {
                service: SERVICE_NAME,
                status,
                body: truncate_body(&body_text),
            });
        }

        unreachable!("retry loop always returns within 2 attempts")
    }
}

fn is_session_fresh(state: &SessionState, failed_generation: Option<u64>) -> bool {
    if !state.authenticated {
        return false;
    }
    match failed_generation {
        None => true,
        Some(failed) => state.generation > failed,
    }
}

fn summarize_status_buckets(payload: &serde_json::Value) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    let Some(obj) = payload.as_object() else {
        return counts;
    };
    for (bucket, value) in obj {
        let len = match value {
            serde_json::Value::Object(map) => Some(map.len()),
            serde_json::Value::Array(arr) => Some(arr.len()),
            _ => None,
        };
        if let Some(n) = len {
            counts.insert(bucket.clone(), n);
        }
    }
    counts
}

async fn parse_json<T: DeserializeOwned>(resp: Response) -> Result<T, ClientError> {
    let bytes = resp.bytes().await?;
    serde_json::from_slice(&bytes).map_err(|source| ClientError::Deserialize {
        service: SERVICE_NAME,
        source,
    })
}
