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
#[derive(Debug, Clone, Parser)]
#[command(name = "calibre-web-next-mcp", version, about)]
pub struct Config {
    /// MCP transport mode.
    #[arg(long, value_enum, env = "MCP_TRANSPORT", default_value_t = TransportMode::Stdio)]
    pub transport: TransportMode,

    /// Bind address when running in `http` transport mode.
    #[arg(long, env = "MCP_HTTP_BIND", default_value = "0.0.0.0:8080")]
    pub http_bind: String,

    /// Optional bearer token protecting the Streamable HTTP MCP endpoint.
    #[arg(long, env = "MCP_HTTP_BEARER_TOKEN")]
    pub http_bearer_token: Option<String>,

    /// Base URL for Calibre-Web-NextGen.
    #[arg(
        long,
        env = "CWNG_URL",
        default_value = "http://calibre-web-automated.calibre.svc.cluster.local:8083"
    )]
    pub cwng_url: String,

    /// Username for Calibre-Web-NextGen authentication.
    #[arg(long, env = "CWNG_USERNAME")]
    pub cwng_username: Option<String>,

    /// Password or app password for Calibre-Web-NextGen authentication.
    #[arg(long, env = "CWNG_PASSWORD")]
    pub cwng_password: Option<String>,

    /// Base URL for Shelfmark (book downloader).
    #[arg(
        long,
        env = "SHELFMARK_URL",
        default_value = "http://calibre-book-downloader.calibre.svc.cluster.local:8084"
    )]
    pub shelfmark_url: String,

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        assert_eq!(cfg.transport, TransportMode::Stdio);
        assert_eq!(cfg.http_bind, "0.0.0.0:8080");
        assert!(cfg.cwng_url.contains("8083"));
        assert!(cfg.shelfmark_url.contains("8084"));
    }

    #[test]
    fn parses_http_transport_and_urls() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--transport",
            "http",
            "--http-bind",
            "127.0.0.1:9090",
            "--cwng-url",
            "http://localhost:8083",
            "--shelfmark-url",
            "http://localhost:8084",
        ]);
        assert_eq!(cfg.transport, TransportMode::Http);
        assert_eq!(cfg.http_bind, "127.0.0.1:9090");
        assert_eq!(cfg.cwng_url, "http://localhost:8083");
        assert_eq!(cfg.shelfmark_url, "http://localhost:8084");
    }
}
