use std::fmt;
use std::time::Duration;

use clap::{Parser, ValueEnum};

/// Supported MCP transport modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TransportMode {
    /// Standard input/output (local IDE and agent integration).
    Stdio,
    /// Streamable HTTP transport (K3s / remote deployment).
    Http,
}

/// CLI and environment configuration for `calibre-web-next-mcp`.
#[derive(Clone, Parser)]
#[command(name = "calibre-web-next-mcp", version, about)]
pub struct Config {
    /// MCP transport mode.
    #[arg(long, value_enum, env = "MCP_TRANSPORT", default_value_t = TransportMode::Stdio)]
    pub transport: TransportMode,

    /// Bind address when running in `http` transport mode.
    #[arg(long, env = "MCP_HTTP_BIND", default_value = "0.0.0.0:8080")]
    pub http_bind: String,

    /// Optional bearer token protecting the Streamable HTTP `/mcp` endpoint.
    #[arg(long, env = "MCP_AUTH_TOKEN")]
    pub auth_token: Option<String>,

    /// Legacy alias for `--auth-token` (`MCP_HTTP_BEARER_TOKEN`).
    #[arg(long, env = "MCP_HTTP_BEARER_TOKEN", hide = true)]
    pub http_bearer_token: Option<String>,

    /// HTTP request timeout in seconds for upstream service calls.
    #[arg(long, env = "MCP_HTTP_TIMEOUT_SECS", default_value_t = 30)]
    pub http_timeout_secs: u64,

    /// Base URL for Calibre-Web-NextGen (optional; leave unset to disable CWNG tools).
    #[arg(long, env = "CWNG_URL")]
    pub cwng_url: Option<String>,

    /// Username for Calibre-Web-NextGen authentication.
    #[arg(long, env = "CWNG_USERNAME")]
    pub cwng_username: Option<String>,

    /// Password or app password for Calibre-Web-NextGen authentication.
    #[arg(long, env = "CWNG_PASSWORD")]
    pub cwng_password: Option<String>,

    /// Use HTTP Basic Auth instead of Session Cookie + CSRF for Calibre-Web-NextGen.
    /// Note: Basic Auth is only accepted on CWNG's allow-listed endpoints and OPDS.
    #[arg(long, env = "CWNG_BASIC_AUTH", default_value_t = false)]
    pub cwng_basic_auth: bool,

    /// Base URL for Shelfmark (optional; leave unset to disable Shelfmark tools).
    #[arg(long, env = "SHELFMARK_URL")]
    pub shelfmark_url: Option<String>,

    /// API key for Shelfmark (`Authorization: Bearer` / `X-Api-Key`).
    #[arg(long, env = "SHELFMARK_API_KEY")]
    pub shelfmark_api_key: Option<String>,

    /// Optional username for Shelfmark session authentication fallback.
    #[arg(long, env = "SHELFMARK_USERNAME")]
    pub shelfmark_username: Option<String>,

    /// Optional password for Shelfmark session authentication fallback.
    #[arg(long, env = "SHELFMARK_PASSWORD")]
    pub shelfmark_password: Option<String>,
}

impl Config {
    /// Returns the effective HTTP bearer token (`MCP_AUTH_TOKEN` takes precedence over
    /// `MCP_HTTP_BEARER_TOKEN`), ignoring empty/whitespace-only values.
    #[must_use]
    pub fn effective_auth_token(&self) -> Option<&str> {
        non_empty(self.auth_token.as_deref())
            .or_else(|| non_empty(self.http_bearer_token.as_deref()))
    }

    /// Returns the configured CWNG base URL if present and non-empty.
    #[must_use]
    pub fn effective_cwng_url(&self) -> Option<&str> {
        non_empty(self.cwng_url.as_deref())
    }

    /// Returns the configured Shelfmark base URL if present and non-empty.
    #[must_use]
    pub fn effective_shelfmark_url(&self) -> Option<&str> {
        non_empty(self.shelfmark_url.as_deref())
    }

    /// Returns the configured upstream HTTP timeout duration.
    #[must_use]
    pub fn http_timeout(&self) -> Duration {
        Duration::from_secs(self.http_timeout_secs.max(1))
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("transport", &self.transport)
            .field("http_bind", &self.http_bind)
            .field("auth_token", &redacted(self.effective_auth_token()))
            .field("http_timeout_secs", &self.http_timeout_secs)
            .field("cwng_url", &self.effective_cwng_url())
            .field("cwng_username", &self.cwng_username)
            .field("cwng_password", &redacted(self.cwng_password.as_deref()))
            .field("cwng_basic_auth", &self.cwng_basic_auth)
            .field("shelfmark_url", &self.effective_shelfmark_url())
            .field(
                "shelfmark_api_key",
                &redacted(self.shelfmark_api_key.as_deref()),
            )
            .field("shelfmark_username", &self.shelfmark_username)
            .field(
                "shelfmark_password",
                &redacted(self.shelfmark_password.as_deref()),
            )
            .finish()
    }
}

pub(crate) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn redacted(value: Option<&str>) -> Option<&'static str> {
    non_empty(value).map(|_| "[REDACTED]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        assert_eq!(cfg.transport, TransportMode::Stdio);
        assert_eq!(cfg.http_bind, "0.0.0.0:8080");
        assert_eq!(cfg.http_timeout_secs, 30);
        assert!(cfg.effective_auth_token().is_none());
        assert!(cfg.effective_cwng_url().is_none());
        assert!(cfg.effective_shelfmark_url().is_none());
        assert!(!cfg.cwng_basic_auth);
    }

    #[test]
    fn parses_http_transport_and_urls() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--transport",
            "http",
            "--http-bind",
            "127.0.0.1:9090",
            "--auth-token",
            "secret-token",
            "--cwng-url",
            "http://localhost:8083",
            "--cwng-basic-auth",
            "--shelfmark-url",
            "http://localhost:8084",
        ]);
        assert_eq!(cfg.transport, TransportMode::Http);
        assert_eq!(cfg.http_bind, "127.0.0.1:9090");
        assert_eq!(cfg.effective_auth_token(), Some("secret-token"));
        assert_eq!(cfg.effective_cwng_url(), Some("http://localhost:8083"));
        assert!(cfg.cwng_basic_auth);
        assert_eq!(cfg.effective_shelfmark_url(), Some("http://localhost:8084"));
    }

    #[test]
    fn debug_redacts_secrets() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--auth-token",
            "top-secret-mcp",
            "--cwng-password",
            "cwng-pass",
            "--shelfmark-api-key",
            "sm-key",
            "--shelfmark-password",
            "sm-pass",
        ]);
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("top-secret-mcp"));
        assert!(!dbg.contains("cwng-pass"));
        assert!(!dbg.contains("sm-key"));
        assert!(!dbg.contains("sm-pass"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn legacy_bearer_token_flag_works() {
        let cfg = Config::parse_from(["calibre-web-next-mcp", "--http-bearer-token", "legacy-tok"]);
        assert_eq!(cfg.effective_auth_token(), Some("legacy-tok"));
    }
}
