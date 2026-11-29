use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use serde::Serialize;

use crate::config::Config;

/// Health payload returned by the `ping` MCP tool and `/healthz` HTTP route.
#[derive(Debug, Clone, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub service: &'static str,
    pub version: &'static str,
    pub cwng_url: String,
    pub shelfmark_url: String,
}

/// MCP server exposing Calibre-Web-NextGen and Shelfmark tools.
#[derive(Debug, Clone)]
pub struct CalibreMcpServer {
    config: Config,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl CalibreMcpServer {
    /// Creates a new MCP server instance with the provided configuration.
    #[must_use]
    pub fn new(config: Config) -> Self {
        Self {
            config,
            tool_router: Self::tool_router(),
        }
    }

    /// Returns a snapshot of server health and configured upstream URLs.
    #[must_use]
    pub fn health(&self) -> HealthResponse {
        HealthResponse {
            status: "ok",
            service: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
            cwng_url: self.config.cwng_url.clone(),
            shelfmark_url: self.config.shelfmark_url.clone(),
        }
    }

    /// Basic health-check tool verifying the MCP server is responsive.
    #[tool(description = "Check MCP server health and configured upstream endpoints")]
    async fn ping(&self) -> String {
        serde_json::to_string(&self.health()).unwrap_or_else(|_| r#"{"status":"ok"}"#.to_string())
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for CalibreMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "MCP server for Calibre-Web-NextGen and Shelfmark. Use the available tools to \
                 inspect, organize, and download books.",
            )
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[tokio::test]
    async fn ping_returns_ok_json() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        let server = CalibreMcpServer::new(cfg);

        let raw = server.ping().await;
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");

        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["service"], "calibre-web-next-mcp");
        assert!(parsed["cwng_url"].as_str().is_some());
        assert!(parsed["shelfmark_url"].as_str().is_some());
    }

    #[test]
    fn server_info_enables_tools() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        let server = CalibreMcpServer::new(cfg);
        let info = server.get_info();

        assert!(info.capabilities.tools.is_some());
        assert_eq!(info.server_info.name, "calibre-web-next-mcp");
    }
}
