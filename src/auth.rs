use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use sha2::{Digest, Sha256};

use crate::clients::{ClientError, CwngClient, CwngConfig, ShelfmarkClient, ShelfmarkConfig};
use crate::config::non_empty;

/// HTTP header carrying the caller's Calibre-Web-NextGen username.
pub const HEADER_CWNG_USERNAME: &str = "x-cwng-username";
/// HTTP header carrying the caller's Calibre-Web-NextGen password or app password.
pub const HEADER_CWNG_PASSWORD: &str = "x-cwng-password";
/// Optional HTTP header (`true` / `1` / `yes`) forcing HTTP Basic Auth for CWNG.
pub const HEADER_CWNG_BASIC_AUTH: &str = "x-cwng-basic-auth";

/// HTTP header carrying the caller's Shelfmark API key.
pub const HEADER_SHELFMARK_API_KEY: &str = "x-shelfmark-api-key";
/// HTTP header carrying the caller's Shelfmark username (session fallback).
pub const HEADER_SHELFMARK_USERNAME: &str = "x-shelfmark-username";
/// HTTP header carrying the caller's Shelfmark password (session fallback).
pub const HEADER_SHELFMARK_PASSWORD: &str = "x-shelfmark-password";

/// Default idle TTL for cached per-user upstream clients.
pub const DEFAULT_CLIENT_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// Default maximum number of cached per-user clients per upstream service.
pub const DEFAULT_CLIENT_CACHE_MAX_ENTRIES: usize = 64;

tokio::task_local! {
    static CURRENT_REQUEST_AUTH: RequestAuth;
}

/// Runs `fut` with per-request authentication context bound to the current Tokio task.
pub async fn with_request_auth<F: Future>(auth: RequestAuth, fut: F) -> F::Output {
    CURRENT_REQUEST_AUTH.scope(auth, fut).await
}

/// Returns the per-request authentication context bound to the current task, or an empty
/// [`RequestAuth`] when running outside an HTTP request scope (e.g., `stdio` mode).
#[must_use]
pub fn current_request_auth() -> RequestAuth {
    CURRENT_REQUEST_AUTH
        .try_with(Clone::clone)
        .unwrap_or_default()
}

/// Per-request credentials extracted from incoming Streamable HTTP headers.
#[derive(Clone, Default)]
pub struct RequestAuth {
    pub cwng: Option<CwngRequestAuth>,
    pub shelfmark: Option<ShelfmarkRequestAuth>,
}

impl fmt::Debug for RequestAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestAuth")
            .field("cwng", &self.cwng)
            .field("shelfmark", &self.shelfmark)
            .finish()
    }
}

/// Per-request Calibre-Web-NextGen credentials extracted from HTTP headers.
#[derive(Clone)]
pub enum CwngRequestAuth {
    Complete {
        username: String,
        password: String,
        use_basic_auth: bool,
    },
    Incomplete {
        message: &'static str,
    },
}

impl fmt::Debug for CwngRequestAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Complete {
                username,
                use_basic_auth,
                ..
            } => f
                .debug_struct("Complete")
                .field("username", username)
                .field("password", &"[REDACTED]")
                .field("use_basic_auth", use_basic_auth)
                .finish(),
            Self::Incomplete { message } => f
                .debug_struct("Incomplete")
                .field("message", message)
                .finish(),
        }
    }
}

/// Per-request Shelfmark credentials extracted from HTTP headers.
#[derive(Clone)]
pub enum ShelfmarkRequestAuth {
    ApiKey(String),
    Session { username: String, password: String },
    Incomplete { message: &'static str },
}

impl fmt::Debug for ShelfmarkRequestAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ApiKey(_) => f.debug_tuple("ApiKey").field(&"[REDACTED]").finish(),
            Self::Session { username, .. } => f
                .debug_struct("Session")
                .field("username", username)
                .field("password", &"[REDACTED]")
                .finish(),
            Self::Incomplete { message } => f
                .debug_struct("Incomplete")
                .field("message", message)
                .finish(),
        }
    }
}

impl RequestAuth {
    /// Extracts per-request upstream credentials from HTTP request headers.
    ///
    /// Partial credential headers (e.g., a username without a password) are represented as
    /// `Incomplete` rather than `None` so callers never silently fall back to server-level
    /// environment credentials.
    #[must_use]
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let cwng_user = header_str(headers, HEADER_CWNG_USERNAME);
        let cwng_pass = header_str(headers, HEADER_CWNG_PASSWORD);
        let cwng_basic_raw = header_str(headers, HEADER_CWNG_BASIC_AUTH);

        let cwng = match (cwng_user, cwng_pass) {
            (Some(username), Some(password)) => Some(CwngRequestAuth::Complete {
                username,
                password,
                use_basic_auth: cwng_basic_raw.as_deref().is_some_and(parse_bool_flag),
            }),
            (Some(_), None) | (None, Some(_)) => Some(CwngRequestAuth::Incomplete {
                message: "both X-CWNG-Username and X-CWNG-Password headers must be provided",
            }),
            (None, None) => None,
        };

        let sm_api_key = header_str(headers, HEADER_SHELFMARK_API_KEY);
        let sm_user = header_str(headers, HEADER_SHELFMARK_USERNAME);
        let sm_pass = header_str(headers, HEADER_SHELFMARK_PASSWORD);

        let shelfmark = if let Some(key) = sm_api_key {
            Some(ShelfmarkRequestAuth::ApiKey(key))
        } else {
            match (sm_user, sm_pass) {
                (Some(username), Some(password)) => {
                    Some(ShelfmarkRequestAuth::Session { username, password })
                }
                (Some(_), None) | (None, Some(_)) => Some(ShelfmarkRequestAuth::Incomplete {
                    message: "both X-Shelfmark-Username and X-Shelfmark-Password headers must be provided",
                }),
                (None, None) => None,
            }
        };

        Self { cwng, shelfmark }
    }
}

struct CacheEntry<T> {
    client: T,
    last_used: Instant,
}

/// Strictly per-user, bounded, TTL-expiring cache for upstream HTTP clients.
///
/// Every entry is keyed by a length-prefixed SHA-256 digest of the full credential tuple
/// (service tag + base URL + auth mode + exact secret material), and owns its own isolated
/// `reqwest::Client`, cookie jar, CSRF state, and single-flight auth lock. Two different users
/// — or the same username with a different password — can never share a cached session.
pub struct ClientCache {
    ttl: Duration,
    max_entries: usize,
    cwng: Mutex<HashMap<[u8; 32], CacheEntry<CwngClient>>>,
    shelfmark: Mutex<HashMap<[u8; 32], CacheEntry<ShelfmarkClient>>>,
}

impl fmt::Debug for ClientCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cwng_entries = self.cwng.lock().map(|m| m.len()).unwrap_or(0);
        let shelfmark_entries = self.shelfmark.lock().map(|m| m.len()).unwrap_or(0);
        f.debug_struct("ClientCache")
            .field("ttl", &self.ttl)
            .field("max_entries", &self.max_entries)
            .field("cwng_entries", &cwng_entries)
            .field("shelfmark_entries", &shelfmark_entries)
            .finish()
    }
}

impl Default for ClientCache {
    fn default() -> Self {
        Self::new(DEFAULT_CLIENT_CACHE_TTL, DEFAULT_CLIENT_CACHE_MAX_ENTRIES)
    }
}

impl ClientCache {
    /// Creates a new per-user client cache with the given idle TTL and per-service capacity.
    #[must_use]
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            ttl,
            max_entries: max_entries.max(1),
            cwng: Mutex::new(HashMap::new()),
            shelfmark: Mutex::new(HashMap::new()),
        }
    }

    /// Returns a cached or freshly created isolated [`CwngClient`] for the exact credential tuple.
    pub fn get_or_create_cwng(
        &self,
        base_url: &str,
        username: &str,
        password: &str,
        use_basic_auth: bool,
        timeout: Duration,
    ) -> Result<CwngClient, ClientError> {
        let key = cwng_cache_key(base_url, username, password, use_basic_auth);
        let now = Instant::now();

        if let Some(existing) = lookup_and_touch(&self.cwng, &key, now, self.ttl) {
            return Ok(existing);
        }

        let cfg = CwngConfig::new(
            base_url,
            Some(username.to_owned()),
            Some(password.to_owned()),
            use_basic_auth,
            timeout,
        )?;
        let fresh = CwngClient::new(cfg)?;

        Ok(insert_or_get(
            &self.cwng,
            key,
            fresh,
            Instant::now(),
            self.ttl,
            self.max_entries,
        ))
    }

    /// Returns a cached or freshly created isolated [`ShelfmarkClient`] for the exact credentials.
    pub fn get_or_create_shelfmark(
        &self,
        base_url: &str,
        auth: &ShelfmarkRequestAuth,
        timeout: Duration,
    ) -> Result<ShelfmarkClient, ClientError> {
        let (key, api_key, username, password) = match auth {
            ShelfmarkRequestAuth::ApiKey(k) => (
                shelfmark_api_key_cache_key(base_url, k),
                Some(k.clone()),
                None,
                None,
            ),
            ShelfmarkRequestAuth::Session { username, password } => (
                shelfmark_session_cache_key(base_url, username, password),
                None,
                Some(username.clone()),
                Some(password.clone()),
            ),
            ShelfmarkRequestAuth::Incomplete { message } => {
                return Err(ClientError::Auth {
                    service: "Shelfmark",
                    message: (*message).to_owned(),
                });
            }
        };

        let now = Instant::now();
        if let Some(existing) = lookup_and_touch(&self.shelfmark, &key, now, self.ttl) {
            return Ok(existing);
        }

        let cfg = ShelfmarkConfig::new(base_url, api_key, username, password, timeout)?;
        let fresh = ShelfmarkClient::new(cfg)?;

        Ok(insert_or_get(
            &self.shelfmark,
            key,
            fresh,
            Instant::now(),
            self.ttl,
            self.max_entries,
        ))
    }
}

fn lookup_and_touch<T: Clone>(
    mutex: &Mutex<HashMap<[u8; 32], CacheEntry<T>>>,
    key: &[u8; 32],
    now: Instant,
    ttl: Duration,
) -> Option<T> {
    let mut map = mutex.lock().unwrap_or_else(|e| e.into_inner());
    prune_expired(&mut map, now, ttl);
    let entry = map.get_mut(key)?;
    entry.last_used = now;
    Some(entry.client.clone())
}

fn insert_or_get<T: Clone>(
    mutex: &Mutex<HashMap<[u8; 32], CacheEntry<T>>>,
    key: [u8; 32],
    fresh: T,
    now: Instant,
    ttl: Duration,
    max_entries: usize,
) -> T {
    let mut map = mutex.lock().unwrap_or_else(|e| e.into_inner());
    prune_expired(&mut map, now, ttl);

    // Double-check in case another concurrent request for the same user populated it first,
    // so concurrent requests share the same single-flight auth lock.
    if let Some(existing) = map.get_mut(&key) {
        existing.last_used = now;
        return existing.client.clone();
    }

    while map.len() >= max_entries {
        let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(k, _)| *k)
        else {
            break;
        };
        map.remove(&oldest_key);
    }

    map.insert(
        key,
        CacheEntry {
            client: fresh.clone(),
            last_used: now,
        },
    );
    fresh
}

fn prune_expired<T>(map: &mut HashMap<[u8; 32], CacheEntry<T>>, now: Instant, ttl: Duration) {
    map.retain(|_, entry| now.saturating_duration_since(entry.last_used) < ttl);
}

fn update_len_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn cwng_cache_key(
    base_url: &str,
    username: &str,
    password: &str,
    use_basic_auth: bool,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    update_len_prefixed(&mut hasher, b"cwng:v1");
    update_len_prefixed(&mut hasher, base_url.as_bytes());
    hasher.update([u8::from(use_basic_auth)]);
    update_len_prefixed(&mut hasher, username.as_bytes());
    update_len_prefixed(&mut hasher, password.as_bytes());
    hasher.finalize().into()
}

fn shelfmark_api_key_cache_key(base_url: &str, api_key: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    update_len_prefixed(&mut hasher, b"shelfmark:apikey:v1");
    update_len_prefixed(&mut hasher, base_url.as_bytes());
    update_len_prefixed(&mut hasher, api_key.as_bytes());
    hasher.finalize().into()
}

fn shelfmark_session_cache_key(base_url: &str, username: &str, password: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    update_len_prefixed(&mut hasher, b"shelfmark:session:v1");
    update_len_prefixed(&mut hasher, base_url.as_bytes());
    update_len_prefixed(&mut hasher, username.as_bytes());
    update_len_prefixed(&mut hasher, password.as_bytes());
    hasher.finalize().into()
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(name)?.to_str().ok()?;
    non_empty(Some(raw)).map(str::to_owned)
}

fn parse_bool_flag(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes"
    )
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn parses_complete_and_partial_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(HEADER_CWNG_USERNAME, HeaderValue::from_static("alice"));
        headers.insert(HEADER_CWNG_PASSWORD, HeaderValue::from_static("secret"));
        headers.insert(HEADER_CWNG_BASIC_AUTH, HeaderValue::from_static("true"));
        headers.insert(
            HEADER_SHELFMARK_API_KEY,
            HeaderValue::from_static("sm-api-key"),
        );

        let auth = RequestAuth::from_headers(&headers);
        assert!(matches!(
            auth.cwng,
            Some(CwngRequestAuth::Complete {
                ref username,
                ref password,
                use_basic_auth: true
            }) if username == "alice" && password == "secret"
        ));
        assert!(matches!(
            auth.shelfmark,
            Some(ShelfmarkRequestAuth::ApiKey(ref key)) if key == "sm-api-key"
        ));

        // Debug output never leaks secrets.
        let dbg = format!("{auth:?}");
        assert!(!dbg.contains("secret"));
        assert!(!dbg.contains("sm-api-key"));
        assert!(dbg.contains("[REDACTED]"));

        // Partial headers must produce Incomplete (never None).
        let mut partial = HeaderMap::new();
        partial.insert(HEADER_CWNG_USERNAME, HeaderValue::from_static("alice"));
        partial.insert(
            HEADER_SHELFMARK_PASSWORD,
            HeaderValue::from_static("only-pw"),
        );
        let partial_auth = RequestAuth::from_headers(&partial);
        assert!(matches!(
            partial_auth.cwng,
            Some(CwngRequestAuth::Incomplete { .. })
        ));
        assert!(matches!(
            partial_auth.shelfmark,
            Some(ShelfmarkRequestAuth::Incomplete { .. })
        ));
    }

    #[test]
    fn cache_keys_isolate_users_passwords_modes_and_boundaries() {
        let k1 = cwng_cache_key("http://cwng:8083", "alice", "pass1", false);
        let k2 = cwng_cache_key("http://cwng:8083", "alice", "pass2", false);
        let k3 = cwng_cache_key("http://cwng:8083", "alice", "pass1", true);
        let k4 = cwng_cache_key("http://cwng:8083", "ab", "c", false);
        let k5 = cwng_cache_key("http://cwng:8083", "a", "bc", false);

        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
        assert_ne!(k4, k5);
    }

    #[test]
    fn cache_evicts_lru_and_expired_entries() {
        let cache = ClientCache::new(Duration::from_secs(60), 2);
        let timeout = Duration::from_secs(5);

        let _ = cache
            .get_or_create_cwng("http://cwng:8083", "u1", "p1", false, timeout)
            .expect("u1");
        let _ = cache
            .get_or_create_cwng("http://cwng:8083", "u2", "p2", false, timeout)
            .expect("u2");
        assert_eq!(cache.cwng.lock().unwrap().len(), 2);

        // Inserting a third distinct user evicts the least-recently-used entry, capping at 2.
        let _ = cache
            .get_or_create_cwng("http://cwng:8083", "u3", "p3", false, timeout)
            .expect("u3");
        assert_eq!(cache.cwng.lock().unwrap().len(), 2);

        // Expired entries are pruned on next access.
        let short_cache = ClientCache::new(Duration::ZERO, 4);
        let _ = short_cache
            .get_or_create_cwng("http://cwng:8083", "u1", "p1", false, timeout)
            .expect("u1");
        let map = short_cache.cwng.lock().unwrap();
        assert_eq!(map.len(), 1);
        drop(map);
        let _ = short_cache
            .get_or_create_cwng("http://cwng:8083", "u2", "p2", false, timeout)
            .expect("u2");
        // u1 was expired and pruned before u2 was inserted.
        assert_eq!(short_cache.cwng.lock().unwrap().len(), 1);
    }
}
