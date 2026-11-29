use std::sync::Arc;

use anyhow::Context;
use axum::{Json, Router, routing::get};
use clap::Parser;
use rmcp::{
    ServiceExt,
    transport::{
        stdio,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};
use tracing_subscriber::EnvFilter;

use calibre_web_next_mcp::{
    config::{Config, TransportMode},
    server::CalibreMcpServer,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Log to stderr so stdout remains clean for the stdio MCP transport.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let config = Config::parse();
    tracing::info!(
        transport = ?config.transport,
        cwng_url = %config.cwng_url,
        shelfmark_url = %config.shelfmark_url,
        "starting calibre-web-next-mcp"
    );

    match config.transport {
        TransportMode::Stdio => run_stdio(config).await,
        TransportMode::Http => run_http(config).await,
    }
}

async fn run_stdio(config: Config) -> anyhow::Result<()> {
    let service = CalibreMcpServer::new(config)
        .serve(stdio())
        .await
        .context("failed to start stdio MCP server")?;
    service.waiting().await?;
    Ok(())
}

fn build_http_router(config: Config) -> Router {
    let health_server = CalibreMcpServer::new(config.clone());
    let mcp_config = config;

    let mcp_service = StreamableHttpService::new(
        move || Ok(CalibreMcpServer::new(mcp_config.clone())),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default(),
    );

    Router::new()
        .route(
            "/healthz",
            get(move || {
                let health = health_server.health();
                async move { Json(health) }
            }),
        )
        .nest_service("/mcp", mcp_service)
}

async fn run_http(config: Config) -> anyhow::Result<()> {
    let bind = config.http_bind.clone();
    let app = build_http_router(config);

    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("failed to bind HTTP listener on {bind}"))?;

    tracing::info!(address = %bind, "listening for Streamable HTTP MCP requests");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server error")?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received");
}

#[cfg(test)]
mod tests {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt as _;

    use super::*;

    #[tokio::test]
    async fn healthz_returns_ok() {
        let cfg = Config::parse_from(["calibre-web-next-mcp", "--transport", "http"]);
        let app = build_http_router(cfg);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), axum::http::StatusCode::OK);
    }
}
