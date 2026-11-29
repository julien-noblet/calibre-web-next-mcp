pub mod cwng;
pub mod shelfmark;

use bytes::Bytes;
use reqwest::StatusCode;
use url::Url;

pub use cwng::{CwngClient, CwngConfig, CwngHealthStatus};
pub use shelfmark::{ShelfmarkClient, ShelfmarkConfig, ShelfmarkHealthStatus};

/// Typed error returned by upstream HTTP clients and server client accessors.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Service URL was not configured.
    #[error("{service} is not configured (set {env_var})")]
    NotConfigured {
        service: &'static str,
        env_var: &'static str,
    },

    /// Configured base URL could not be parsed.
    #[error("invalid {service} base URL `{url}`: {source}")]
    InvalidBaseUrl {
        service: &'static str,
        url: String,
        #[source]
        source: url::ParseError,
    },

    /// Network, TLS, timeout, or reqwest error.
    #[error("HTTP transport error: {0}")]
    Http(#[from] reqwest::Error),

    /// Upstream authentication failed (e.g., bad credentials, missing CSRF token).
    #[error("authentication failed for {service}: {message}")]
    Auth {
        service: &'static str,
        message: String,
    },

    /// Upstream rate limit triggered (e.g., CWNG 3/min login limit).
    #[error("rate limited by {service}: {message}")]
    RateLimited {
        service: &'static str,
        message: String,
    },

    /// Upstream returned a non-success HTTP status code.
    #[error("{service} returned HTTP {status}: {body}")]
    Api {
        service: &'static str,
        status: StatusCode,
        body: String,
    },

    /// Upstream returned invalid JSON for the expected response type.
    #[error("failed to deserialize {service} response: {source}")]
    Deserialize {
        service: &'static str,
        #[source]
        source: serde_json::Error,
    },
}

/// Binary payload returned by download endpoints (books, covers, exports).
#[derive(Debug, Clone)]
pub struct DownloadedFile {
    pub bytes: Bytes,
    pub content_type: Option<String>,
    pub filename: Option<String>,
}

/// Parses and normalizes a service base URL (stripping trailing slashes).
pub(crate) fn parse_base_url(service: &'static str, raw: &str) -> Result<Url, ClientError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = Url::parse(trimmed).map_err(|source| ClientError::InvalidBaseUrl {
        service,
        url: raw.to_string(),
        source,
    })?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(ClientError::InvalidBaseUrl {
            service,
            url: raw.to_string(),
            source: url::ParseError::RelativeUrlWithoutBase,
        });
    }
    Ok(url)
}

/// Builds a full URL from a normalized base URL and a relative path.
pub(crate) fn join_path(base_url: &Url, path: &str) -> String {
    let base = base_url.as_str().trim_end_matches('/');
    if path.starts_with('/') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

/// Truncates an error body so large HTML error pages don't overwhelm logs or MCP responses.
pub(crate) fn truncate_body(body: &str) -> String {
    const MAX_LEN: usize = 512;
    let trimmed = body.trim();
    if trimmed.len() <= MAX_LEN {
        trimmed.to_string()
    } else {
        let mut end = MAX_LEN;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &trimmed[..end])
    }
}

/// Extracts a filename from a `Content-Disposition` header if present.
pub(crate) fn parse_content_disposition_filename(header: &str) -> Option<String> {
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed
            .strip_prefix("filename=")
            .or_else(|| trimmed.strip_prefix("FILENAME="))
        {
            let name = rest.trim().trim_matches('"').trim_matches('\'');
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}
