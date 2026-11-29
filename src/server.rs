use std::sync::Arc;
use std::time::Duration;

use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use serde::Serialize;

use crate::auth::{
    ClientCache, CwngRequestAuth, RequestAuth, current_request_auth, with_request_auth,
};
use crate::clients::{
    ClientError, CwngClient, CwngConfig, CwngHealthStatus, ShelfmarkClient, ShelfmarkConfig,
    ShelfmarkHealthStatus,
};
use crate::config::Config;

/// Lightweight liveness payload returned by the `ping` MCP tool and `/healthz` HTTP route.
#[derive(Debug, Clone, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub service: &'static str,
    pub version: &'static str,
    pub cwng_configured: bool,
    pub cwng_url: Option<String>,
    pub shelfmark_configured: bool,
    pub shelfmark_url: Option<String>,
}

/// Per-service connectivity status returned by the `health` MCP tool.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServiceCheck<T> {
    Ok { details: T },
    Error { error: String },
    NotConfigured,
}

/// Live connectivity and authentication report returned by the `health` MCP tool.
#[derive(Debug, Clone, Serialize)]
pub struct LiveHealthResponse {
    pub status: &'static str,
    pub service: &'static str,
    pub version: &'static str,
    pub cwng: ServiceCheck<CwngHealthStatus>,
    pub shelfmark: ServiceCheck<ShelfmarkHealthStatus>,
}

/// MCP server exposing Calibre-Web-NextGen and Shelfmark tools.
#[derive(Debug, Clone)]
pub struct CalibreMcpServer {
    cwng: Option<CwngClient>,
    shelfmark: Option<ShelfmarkClient>,
    http_timeout: Duration,
    client_cache: Arc<ClientCache>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl CalibreMcpServer {
    /// Creates a new MCP server instance from [`Config`], initializing any configured
    /// upstream HTTP clients.
    pub fn new(config: Config) -> Result<Self, ClientError> {
        let timeout = config.http_timeout();

        let cwng = match config.effective_cwng_url() {
            Some(url) => {
                let cwng_cfg = CwngConfig::new(
                    url,
                    config.cwng_username.clone(),
                    config.cwng_password.clone(),
                    config.cwng_basic_auth,
                    timeout,
                )?;
                Some(CwngClient::new(cwng_cfg)?)
            }
            None => None,
        };

        let shelfmark = match config.effective_shelfmark_url() {
            Some(url) => {
                let sm_cfg = ShelfmarkConfig::new(
                    url,
                    config.shelfmark_api_key.clone(),
                    config.shelfmark_username.clone(),
                    config.shelfmark_password.clone(),
                    timeout,
                )?;
                Some(ShelfmarkClient::new(sm_cfg)?)
            }
            None => None,
        };

        Ok(Self::from_clients_with_timeout(cwng, shelfmark, timeout))
    }

    /// Creates a server directly from optional pre-built clients.
    #[must_use]
    pub fn from_clients(cwng: Option<CwngClient>, shelfmark: Option<ShelfmarkClient>) -> Self {
        Self::from_clients_with_timeout(cwng, shelfmark, Duration::from_secs(30))
    }

    fn from_clients_with_timeout(
        cwng: Option<CwngClient>,
        shelfmark: Option<ShelfmarkClient>,
        http_timeout: Duration,
    ) -> Self {
        Self {
            cwng,
            shelfmark,
            http_timeout,
            client_cache: Arc::new(ClientCache::default()),
            tool_router: Self::tool_router()
                + Self::cwng_catalog_router()
                + Self::cwng_organization_router()
                + Self::cwng_metadata_router()
                + Self::cwng_files_router()
                + Self::cwng_admin_router()
                + Self::shelfmark_tool_router(),
        }
    }

    /// Returns metadata and JSON schemas for all registered MCP tools.
    #[must_use]
    pub fn list_tools(&self) -> Vec<rmcp::model::Tool> {
        self.tool_router.list_all()
    }

    /// Returns the effective Calibre-Web-NextGen client for the current request, or
    /// [`ClientError::NotConfigured`] if `CWNG_URL` is unset.
    ///
    /// When the incoming HTTP request carries `X-CWNG-Username` / `X-CWNG-Password` headers,
    /// returns an isolated per-user client from the session cache; otherwise falls back to
    /// the server's default client.
    pub fn cwng(&self) -> Result<CwngClient, ClientError> {
        let default_client = self.cwng.as_ref().ok_or(ClientError::NotConfigured {
            service: "Calibre-Web-NextGen",
            env_var: "CWNG_URL",
        })?;

        match current_request_auth().cwng {
            Some(CwngRequestAuth::Complete {
                username,
                password,
                use_basic_auth,
            }) => self.client_cache.get_or_create_cwng(
                default_client.base_url(),
                &username,
                &password,
                use_basic_auth,
                self.http_timeout,
            ),
            Some(CwngRequestAuth::Incomplete { message }) => Err(ClientError::Auth {
                service: "Calibre-Web-NextGen",
                message: message.to_owned(),
            }),
            None => Ok(default_client.clone()),
        }
    }

    /// Returns the effective Shelfmark client for the current request, or
    /// [`ClientError::NotConfigured`] if `SHELFMARK_URL` is unset.
    ///
    /// When the incoming HTTP request carries `X-Shelfmark-Api-Key` or
    /// `X-Shelfmark-Username` / `X-Shelfmark-Password` headers, returns an isolated per-user
    /// client from the session cache; otherwise falls back to the server's default client.
    pub fn shelfmark(&self) -> Result<ShelfmarkClient, ClientError> {
        let default_client = self.shelfmark.as_ref().ok_or(ClientError::NotConfigured {
            service: "Shelfmark",
            env_var: "SHELFMARK_URL",
        })?;

        match current_request_auth().shelfmark {
            Some(auth) => self.client_cache.get_or_create_shelfmark(
                default_client.base_url(),
                &auth,
                self.http_timeout,
            ),
            None => Ok(default_client.clone()),
        }
    }

    /// Returns a fast liveness snapshot of the server and configured upstream endpoints.
    #[must_use]
    pub fn health(&self) -> HealthResponse {
        HealthResponse {
            status: "ok",
            service: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
            cwng_configured: self.cwng.is_some(),
            cwng_url: self.cwng.as_ref().map(|c| c.base_url().to_owned()),
            shelfmark_configured: self.shelfmark.is_some(),
            shelfmark_url: self.shelfmark.as_ref().map(|c| c.base_url().to_owned()),
        }
    }

    /// Performs live connectivity and authentication checks against configured upstreams
    /// using the effective (per-request header or default) credentials.
    pub async fn live_health(&self) -> LiveHealthResponse {
        let cwng_fut = async {
            match self.cwng() {
                Ok(client) => match client.health_check().await {
                    Ok(details) => ServiceCheck::Ok { details },
                    Err(err) => ServiceCheck::Error {
                        error: err.to_string(),
                    },
                },
                Err(ClientError::NotConfigured { .. }) => ServiceCheck::NotConfigured,
                Err(err) => ServiceCheck::Error {
                    error: err.to_string(),
                },
            }
        };

        let shelfmark_fut = async {
            match self.shelfmark() {
                Ok(client) => match client.health_check().await {
                    Ok(details) => ServiceCheck::Ok { details },
                    Err(err) => ServiceCheck::Error {
                        error: err.to_string(),
                    },
                },
                Err(ClientError::NotConfigured { .. }) => ServiceCheck::NotConfigured,
                Err(err) => ServiceCheck::Error {
                    error: err.to_string(),
                },
            }
        };

        let (cwng, shelfmark) = tokio::join!(cwng_fut, shelfmark_fut);

        let any_error = matches!(cwng, ServiceCheck::Error { .. })
            || matches!(shelfmark, ServiceCheck::Error { .. });

        LiveHealthResponse {
            status: if any_error { "degraded" } else { "ok" },
            service: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
            cwng,
            shelfmark,
        }
    }

    /// Basic liveness check verifying the MCP server is responsive and showing configured URLs.
    #[tool(description = "Check MCP server liveness and which upstream services are configured")]
    async fn ping(&self) -> String {
        serde_json::to_string(&self.health()).unwrap_or_else(|_| r#"{"status":"ok"}"#.to_string())
    }

    /// Live connectivity and authentication check against configured CWNG and Shelfmark instances.
    #[tool(
        name = "health",
        description = "Check live connectivity and authentication against configured Calibre-Web-NextGen and Shelfmark instances"
    )]
    async fn health_tool(&self) -> String {
        let report = self.live_health().await;
        serde_json::to_string(&report).unwrap_or_else(|_| r#"{"status":"error"}"#.to_string())
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for CalibreMcpServer {
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        let auth = context
            .extensions
            .get::<axum::http::request::Parts>()
            .map(|parts| RequestAuth::from_headers(&parts.headers))
            .unwrap_or_default();
        let tcc = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        with_request_auth(auth, self.tool_router.call(tcc)).await
    }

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
    async fn ping_works_with_unconfigured_services() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        let server = CalibreMcpServer::new(cfg).expect("server");

        assert!(matches!(
            server.cwng(),
            Err(ClientError::NotConfigured {
                env_var: "CWNG_URL",
                ..
            })
        ));
        assert!(matches!(
            server.shelfmark(),
            Err(ClientError::NotConfigured {
                env_var: "SHELFMARK_URL",
                ..
            })
        ));

        let raw = server.ping().await;
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["service"], "calibre-web-next-mcp");
        assert_eq!(parsed["cwng_configured"], false);
        assert_eq!(parsed["shelfmark_configured"], false);
    }

    #[tokio::test]
    async fn health_tool_reports_not_configured_cleanly() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        let server = CalibreMcpServer::new(cfg).expect("server");

        let raw = server.health_tool().await;
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["cwng"]["status"], "not_configured");
        assert_eq!(parsed["shelfmark"]["status"], "not_configured");
    }

    #[test]
    fn server_info_enables_tools() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        let server = CalibreMcpServer::new(cfg).expect("server");
        let info = server.get_info();

        assert!(info.capabilities.tools.is_some());
        assert_eq!(info.server_info.name, "calibre-web-next-mcp");
    }
}
