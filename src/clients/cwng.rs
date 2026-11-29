use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use reqwest::{Method, RequestBuilder, Response, StatusCode, multipart};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock};
use url::Url;

use crate::clients::{
    ClientError, DownloadedFile, join_path, parse_base_url, parse_content_disposition_filename,
    truncate_body,
};
use crate::config::non_empty;

const SERVICE_NAME: &str = "Calibre-Web-NextGen";
const CSRF_HEADER: &str = "X-CSRFToken";

/// Configuration for [`CwngClient`].
#[derive(Clone)]
pub struct CwngConfig {
    pub base_url: Url,
    pub username: Option<String>,
    pub password: Option<String>,
    pub use_basic_auth: bool,
    pub timeout: Duration,
}

impl CwngConfig {
    /// Parses and validates a CWNG configuration from raw values.
    pub fn new(
        raw_base_url: &str,
        username: Option<String>,
        password: Option<String>,
        use_basic_auth: bool,
        timeout: Duration,
    ) -> Result<Self, ClientError> {
        let base_url = parse_base_url(SERVICE_NAME, raw_base_url)?;
        Ok(Self {
            base_url,
            username: non_empty(username.as_deref()).map(str::to_owned),
            password: non_empty(password.as_deref()).map(str::to_owned),
            use_basic_auth,
            timeout,
        })
    }
}

impl fmt::Debug for CwngConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CwngConfig")
            .field("base_url", &self.base_url.as_str())
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("use_basic_auth", &self.use_basic_auth)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Structured health check result for Calibre-Web-NextGen.
#[derive(Debug, Clone, Serialize)]
pub struct CwngHealthStatus {
    pub healthy: bool,
    pub base_url: String,
    pub auth_mode: &'static str,
    pub api_version: Option<String>,
    pub authenticated: bool,
    pub username: Option<String>,
}

#[derive(Clone)]
enum AuthMode {
    Session { username: String, password: String },
    Basic { username: String, password: String },
    Anonymous,
}

impl AuthMode {
    fn label(&self) -> &'static str {
        match self {
            Self::Session { .. } => "session_csrf",
            Self::Basic { .. } => "basic",
            Self::Anonymous => "anonymous",
        }
    }
}

#[derive(Default)]
struct SessionState {
    csrf_token: Option<String>,
    authenticated: bool,
    generation: u64,
}

struct CwngInner {
    http: reqwest::Client,
    base_url: Url,
    auth_mode: AuthMode,
    session: RwLock<SessionState>,
    auth_lock: Mutex<()>,
}

/// Async HTTP client for Calibre-Web-NextGen (`/api/v1/*` and legacy routes).
///
/// Cloning `CwngClient` shares the underlying connection pool, cookie jar, and
/// single-flight authentication lock so concurrent MCP requests never trigger
/// login storms against CWNG's 3/min login rate limit.
#[derive(Clone)]
pub struct CwngClient {
    inner: Arc<CwngInner>,
}

impl fmt::Debug for CwngClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CwngClient")
            .field("base_url", &self.inner.base_url.as_str())
            .field("auth_mode", &self.inner.auth_mode.label())
            .finish()
    }
}

#[derive(Deserialize)]
struct CsrfResponse {
    csrf_token: String,
}

#[derive(Deserialize)]
struct CwngApiHealth {
    status: String,
    api: Option<String>,
}

impl CwngClient {
    /// Creates a new [`CwngClient`] with cookie persistence enabled.
    pub fn new(config: CwngConfig) -> Result<Self, ClientError> {
        let http = reqwest::Client::builder()
            .cookie_store(true)
            .timeout(config.timeout)
            .build()?;

        let auth_mode = match (config.username, config.password, config.use_basic_auth) {
            (Some(username), Some(password), true) => AuthMode::Basic { username, password },
            (Some(username), Some(password), false) => AuthMode::Session { username, password },
            _ => AuthMode::Anonymous,
        };

        Ok(Self {
            inner: Arc::new(CwngInner {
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
        let resp = self
            .send_with_retry(Method::GET, |client| client.get(&url))
            .await?;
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
            .send_with_retry(Method::GET, |client| client.get(&url).query(query))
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
            .send_with_retry(Method::POST, |client| client.post(&url).json(body))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `POST` request with a JSON body, returning parsed JSON if the upstream
    /// responds with JSON, or a structured `{"ok": true, ...}` payload for `204 No Content`
    /// or HTML redirect responses (such as CWNG legacy `/magicshelf/*` routes).
    pub async fn post_json_or_ok<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<serde_json::Value, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::POST, |client| client.post(&url).json(body))
            .await?;
        parse_json_or_ok(resp).await
    }

    /// Performs a `POST` request without a body and deserializes the JSON response.
    pub async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::POST, |client| client.post(&url))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `POST` request without a body, tolerating empty `204 No Content` or
    /// non-JSON redirect responses (e.g., shelf/magic-shelf delete routes).
    pub async fn post_empty_or_ok(&self, path: &str) -> Result<serde_json::Value, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::POST, |client| client.post(&url))
            .await?;
        parse_json_or_ok(resp).await
    }

    /// Performs a `POST` request expecting no response body (e.g., `204 No Content`).
    pub async fn post_no_content(&self, path: &str) -> Result<(), ClientError> {
        let url = join_path(&self.inner.base_url, path);
        self.send_with_retry(Method::POST, |client| client.post(&url))
            .await?;
        Ok(())
    }

    /// Performs a `PUT` request with a JSON body and deserializes the JSON response.
    pub async fn put_json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::PUT, |client| client.put(&url).json(body))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `PUT` request with a JSON body, returning parsed JSON or `{"ok": true}` on
    /// `204 No Content` / empty body.
    pub async fn put_json_or_ok<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<serde_json::Value, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::PUT, |client| client.put(&url).json(body))
            .await?;
        parse_json_or_ok(resp).await
    }

    /// Performs a `PUT` request without a body, returning parsed JSON or `{"ok": true}` on
    /// `204 No Content` / empty body.
    pub async fn put_empty_or_ok(&self, path: &str) -> Result<serde_json::Value, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::PUT, |client| client.put(&url))
            .await?;
        parse_json_or_ok(resp).await
    }

    /// Performs a `PATCH` request with a JSON body and deserializes the JSON response.
    pub async fn patch_json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::PATCH, |client| client.patch(&url).json(body))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `PATCH` request with a JSON body, returning parsed JSON or `{"ok": true}` on
    /// `204 No Content` / empty body.
    pub async fn patch_json_or_ok<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<serde_json::Value, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::PATCH, |client| client.patch(&url).json(body))
            .await?;
        parse_json_or_ok(resp).await
    }

    /// Performs a generic HTTP request with optional query parameters and optional JSON body,
    /// returning parsed JSON or `{"ok": true}` on empty / `204 No Content` responses.
    pub async fn request_json_or_ok(
        &self,
        method: Method,
        path: &str,
        query: Option<&serde_json::Map<String, serde_json::Value>>,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(method.clone(), |client| {
                let mut req = client.request(method.clone(), &url);
                if let Some(q) = query {
                    req = req.query(q);
                }
                if let Some(b) = body {
                    req = req.json(b);
                }
                req
            })
            .await?;
        parse_json_or_ok(resp).await
    }

    /// Performs a `POST` request with a JSON body and returns raw downloaded bytes plus
    /// the optional `X-Export-Count` header (used by `POST /api/v1/books/export`).
    pub async fn post_json_download<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<(DownloadedFile, Option<String>), ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::POST, |client| client.post(&url).json(body))
            .await?;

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
        let export_count = resp
            .headers()
            .get("X-Export-Count")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = resp.bytes().await?;

        Ok((
            DownloadedFile {
                bytes,
                content_type,
                filename,
            },
            export_count,
        ))
    }

    /// Performs a `DELETE` request and deserializes the JSON response.
    pub async fn delete_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::DELETE, |client| client.delete(&url))
            .await?;
        parse_json(resp).await
    }

    /// Performs a `DELETE` request expecting no response body (e.g., `204 No Content`).
    pub async fn delete_no_content(&self, path: &str) -> Result<(), ClientError> {
        let url = join_path(&self.inner.base_url, path);
        self.send_with_retry(Method::DELETE, |client| client.delete(&url))
            .await?;
        Ok(())
    }

    /// Performs a `DELETE` request, returning parsed JSON if present or `{"ok": true}` on
    /// `204 No Content` / empty body.
    pub async fn delete_or_ok(&self, path: &str) -> Result<serde_json::Value, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::DELETE, |client| client.delete(&url))
            .await?;
        parse_json_or_ok(resp).await
    }

    /// Performs a `POST` request with `application/x-www-form-urlencoded` body.
    pub async fn post_form<F: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        form: &F,
    ) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::POST, |client| client.post(&url).form(form))
            .await?;
        parse_json(resp).await
    }

    /// Uploads a binary file as `multipart/form-data` and deserializes the JSON response.
    pub async fn upload_file<T: DeserializeOwned>(
        &self,
        path: &str,
        field_name: &str,
        filename: &str,
        content_type: Option<&str>,
        data: Vec<u8>,
    ) -> Result<T, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::POST, |client| {
                let base_part = multipart::Part::bytes(data.clone()).file_name(filename.to_owned());
                let part = match content_type {
                    Some(mime) => base_part.mime_str(mime).unwrap_or_else(|_| {
                        multipart::Part::bytes(data.clone()).file_name(filename.to_owned())
                    }),
                    None => base_part,
                };
                let form = multipart::Form::new().part(field_name.to_owned(), part);
                client.post(&url).multipart(form)
            })
            .await?;
        parse_json(resp).await
    }

    /// Downloads raw bytes from a binary endpoint (e.g., `/download/<id>/<fmt>` or `/cover/<id>`).
    pub async fn download_bytes(&self, path: &str) -> Result<DownloadedFile, ClientError> {
        let url = join_path(&self.inner.base_url, path);
        let resp = self
            .send_with_retry(Method::GET, |client| client.get(&url))
            .await?;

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

    /// Returns the authenticated user payload from `GET /api/v1/auth/me`.
    pub async fn me(&self) -> Result<serde_json::Value, ClientError> {
        self.get_json("/api/v1/auth/me").await
    }

    /// Checks CWNG health (`GET /api/v1/health`) and verifies authentication (`GET /api/v1/auth/me`)
    /// when credentials are configured.
    pub async fn health_check(&self) -> Result<CwngHealthStatus, ClientError> {
        let health_url = join_path(&self.inner.base_url, "/api/v1/health");
        let resp = self.inner.http.get(&health_url).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = truncate_body(&resp.text().await.unwrap_or_default());
            return Err(ClientError::Api {
                service: SERVICE_NAME,
                status,
                body,
            });
        }
        let api_health: CwngApiHealth = parse_json(resp).await?;

        let (authenticated, username) = match &self.inner.auth_mode {
            AuthMode::Anonymous => (false, None),
            AuthMode::Session { .. } | AuthMode::Basic { .. } => {
                let me = self.me().await?;
                let user = extract_username(&me);
                (true, user)
            }
        };

        Ok(CwngHealthStatus {
            healthy: api_health.status.eq_ignore_ascii_case("ok"),
            base_url: self.inner.base_url.to_string(),
            auth_mode: self.inner.auth_mode.label(),
            api_version: api_health.api,
            authenticated,
            username,
        })
    }

    /// Ensures a valid session cookie and CSRF token exist for `Session` auth mode.
    ///
    /// Uses a single-flight mutex + generation counter so concurrent callers encountering
    /// a `401` share a single re-login instead of hitting CWNG's 3/min login rate limit.
    async fn ensure_authenticated(
        &self,
        failed_generation: Option<u64>,
    ) -> Result<(Option<String>, u64), ClientError> {
        let (username, password) = match &self.inner.auth_mode {
            AuthMode::Session { username, password } => (username.as_str(), password.as_str()),
            AuthMode::Basic { .. } | AuthMode::Anonymous => return Ok((None, 0)),
        };

        // Fast path: already authenticated (or refreshed by another task since `failed_generation`).
        {
            let state = self.inner.session.read().await;
            if is_session_fresh(&state, failed_generation) {
                return Ok((state.csrf_token.clone(), state.generation));
            }
        }

        // Slow path: serialize login attempts behind `auth_lock`.
        let _guard = self.inner.auth_lock.lock().await;

        // Re-check after acquiring lock in case another task already refreshed the session.
        {
            let state = self.inner.session.read().await;
            if is_session_fresh(&state, failed_generation) {
                return Ok((state.csrf_token.clone(), state.generation));
            }
        }

        tracing::debug!(base_url = %self.inner.base_url, "authenticating CWNG session");

        // Step 1: Fetch CSRF token & initial session cookie.
        let csrf_url = join_path(&self.inner.base_url, "/api/v1/auth/csrf");
        let csrf_resp = self.inner.http.get(&csrf_url).send().await?;
        let csrf_status = csrf_resp.status();
        if !csrf_status.is_success() {
            let body = truncate_body(&csrf_resp.text().await.unwrap_or_default());
            return Err(ClientError::Auth {
                service: SERVICE_NAME,
                message: format!("GET /api/v1/auth/csrf returned HTTP {csrf_status}: {body}"),
            });
        }
        let csrf_payload: CsrfResponse = parse_json(csrf_resp).await?;
        let mut csrf_token = csrf_payload.csrf_token;
        if csrf_token.is_empty() {
            return Err(ClientError::Auth {
                service: SERVICE_NAME,
                message: "empty csrf_token returned by /api/v1/auth/csrf".to_string(),
            });
        }

        // Step 2: POST /api/v1/auth/login with X-CSRFToken and JSON credentials.
        let login_url = join_path(&self.inner.base_url, "/api/v1/auth/login");
        let login_body = serde_json::json!({
            "username": username,
            "password": password,
            "remember": true,
        });
        let login_resp = self
            .inner
            .http
            .post(&login_url)
            .header(CSRF_HEADER, &csrf_token)
            .json(&login_body)
            .send()
            .await?;

        let login_status = login_resp.status();
        if login_status == StatusCode::TOO_MANY_REQUESTS {
            let body = truncate_body(&login_resp.text().await.unwrap_or_default());
            return Err(ClientError::RateLimited {
                service: SERVICE_NAME,
                message: format!("login rate limit exceeded: {body}"),
            });
        }
        if login_status == StatusCode::UNAUTHORIZED || login_status == StatusCode::FORBIDDEN {
            let body = truncate_body(&login_resp.text().await.unwrap_or_default());
            return Err(ClientError::Auth {
                service: SERVICE_NAME,
                message: format!("login rejected (HTTP {login_status}): {body}"),
            });
        }
        if !login_status.is_success() {
            let body = truncate_body(&login_resp.text().await.unwrap_or_default());
            return Err(ClientError::Api {
                service: SERVICE_NAME,
                status: login_status,
                body,
            });
        }

        // If the login response rotates/returns a CSRF token, capture it.
        if let Ok(login_json) = login_resp.json::<serde_json::Value>().await
            && let Some(rotated) = login_json.get("csrf_token").and_then(|v| v.as_str())
            && !rotated.is_empty()
        {
            csrf_token = rotated.to_owned();
        }

        let mut state = self.inner.session.write().await;
        state.csrf_token = Some(csrf_token.clone());
        state.authenticated = true;
        state.generation += 1;
        let generation = state.generation;

        Ok((Some(csrf_token), generation))
    }

    /// Sends a request with appropriate auth headers and performs at most one
    /// single-flight re-authentication if a `Session` request fails with 401/CSRF 403.
    async fn send_with_retry<F>(
        &self,
        method: Method,
        mut build_req: F,
    ) -> Result<Response, ClientError>
    where
        F: FnMut(&reqwest::Client) -> RequestBuilder,
    {
        let mut failed_generation: Option<u64> = None;

        for attempt in 0..2 {
            let (csrf_token, generation) = self.ensure_authenticated(failed_generation).await?;

            let mut req = build_req(&self.inner.http);
            match &self.inner.auth_mode {
                AuthMode::Session { .. } => {
                    if is_mutating(&method)
                        && let Some(ref token) = csrf_token
                    {
                        req = req.header(CSRF_HEADER, token);
                    }
                }
                AuthMode::Basic { username, password } => {
                    // Per docs/api-coverage.md: Basic Auth requests omit X-CSRFToken,
                    // X-CWNG-Client, and Sec-Fetch-Site.
                    req = req.basic_auth(username, Some(password));
                }
                AuthMode::Anonymous => {}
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
            let can_retry = attempt == 0
                && matches!(self.inner.auth_mode, AuthMode::Session { .. })
                && (status == StatusCode::UNAUTHORIZED
                    || (status == StatusCode::FORBIDDEN
                        && looks_like_csrf_or_session_error(&body_text)));

            if can_retry {
                tracing::debug!(
                    status = %status,
                    generation,
                    "CWNG session/CSRF expired; re-authenticating once"
                );
                failed_generation = Some(generation);
                continue;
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
    if !state.authenticated || state.csrf_token.is_none() {
        return false;
    }
    match failed_generation {
        None => true,
        Some(failed) => state.generation > failed,
    }
}

fn is_mutating(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

fn looks_like_csrf_or_session_error(body: &str) -> bool {
    let lower = body.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower.contains("csrf")
        || lower.contains("session")
        || lower.contains("expired")
        || lower.contains("not authenticated")
}

fn extract_username(me: &serde_json::Value) -> Option<String> {
    me.get("username")
        .or_else(|| me.get("name"))
        .or_else(|| me.get("user").and_then(|u| u.get("username")))
        .or_else(|| me.get("user").and_then(|u| u.get("name")))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

async fn parse_json<T: DeserializeOwned>(resp: Response) -> Result<T, ClientError> {
    let bytes = resp.bytes().await?;
    serde_json::from_slice(&bytes).map_err(|source| ClientError::Deserialize {
        service: SERVICE_NAME,
        source,
    })
}

async fn parse_json_or_ok(resp: Response) -> Result<serde_json::Value, ClientError> {
    let status = resp.status();
    let final_url = resp.url().to_string();
    let is_json_ct = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("json"));

    let bytes = resp.bytes().await?;
    let trimmed = bytes.trim_ascii();
    if status == StatusCode::NO_CONTENT || trimmed.is_empty() {
        return Ok(serde_json::json!({
            "ok": true,
            "status": status.as_u16(),
        }));
    }

    if is_json_ct || trimmed.starts_with(b"{") || trimmed.starts_with(b"[") {
        return serde_json::from_slice(trimmed).map_err(|source| ClientError::Deserialize {
            service: SERVICE_NAME,
            source,
        });
    }

    // Legacy routes (e.g., /magicshelf/*) may return 302 -> 200 HTML on success.
    Ok(serde_json::json!({
        "ok": true,
        "status": status.as_u16(),
        "url": final_url,
    }))
}
