use anyhow::Context;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use calibre_web_next_mcp::{
    config::{Config, TransportMode},
    server::CalibreMcpServer,
    transport::{run_http, run_stdio},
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
    let allowed_hosts = config
        .effective_allowed_hosts()
        .context("invalid MCP_ALLOWED_HOSTS configuration")?;
    tracing::info!(
        transport = ?config.transport,
        allowed_hosts = ?allowed_hosts,
        cwng_url = ?config.effective_cwng_url(),
        shelfmark_url = ?config.effective_shelfmark_url(),
        "starting calibre-web-next-mcp"
    );

    let transport = config.transport;
    let http_bind = config.http_bind.clone();
    let auth_token = config.effective_auth_token().map(str::to_owned);

    let server = CalibreMcpServer::new(config).context("failed to initialize MCP server")?;

    match transport {
        TransportMode::Stdio => run_stdio(server).await,
        TransportMode::Http => run_http(server, &http_bind, auth_token, allowed_hosts).await,
    }
}
