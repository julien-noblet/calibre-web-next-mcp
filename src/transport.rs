use std::sync::Arc;

use anyhow::Context;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use rmcp::{
    ServiceExt,
    transport::{
        stdio,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};

use crate::{
    config::{AllowedHostEntry, AllowedHosts, parse_host_authority},
    server::CalibreMcpServer,
};

/// Runs the MCP server over standard input/output (`stdio` transport).
pub async fn run_stdio(server: CalibreMcpServer) -> anyhow::Result<()> {
    let service = server
        .serve(stdio())
        .await
        .context("failed to start stdio MCP server")?;
    service.waiting().await?;
    Ok(())
}

fn streamable_http_config(allowed_hosts: &AllowedHosts) -> StreamableHttpServerConfig {
    let config = StreamableHttpServerConfig::default();
    match allowed_hosts {
        AllowedHosts::DefaultLoopback => config,
        // `AllowList` is enforced by our own Axum middleware (which supports CIDRs in addition to
        // hostnames/`host:port`), while `Any` disables host filtering completely.
        AllowedHosts::AllowList(_) | AllowedHosts::Any => config.disable_allowed_hosts(),
    }
}

/// Builds the Axum router serving `/healthz` (unauthenticated) and `/mcp` (Streamable HTTP,
/// optionally protected by a static bearer token and configured `Host` allow-list).
pub fn build_http_router(
    server: CalibreMcpServer,
    bearer_token: Option<String>,
    allowed_hosts: AllowedHosts,
) -> Router {
    let health_server = server.clone();
    let mcp_server = server;

    let mcp_service = StreamableHttpService::new(
        move || Ok(mcp_server.clone()),
        Arc::new(LocalSessionManager::default()),
        streamable_http_config(&allowed_hosts),
    );

    let mut mcp_router = Router::new().nest_service("/mcp", mcp_service);

    // Enforce custom allow-list (hostnames, `host:port`, IPs, and IPv4/IPv6 CIDRs) inside
    // `require_bearer_auth` so unauthenticated requests still get `401 Unauthorized` first.
    if let AllowedHosts::AllowList(entries) = allowed_hosts {
        let entries = Arc::new(entries);
        mcp_router = mcp_router.layer(middleware::from_fn_with_state(
            entries,
            require_allowed_host,
        ));
    }

    if let Some(token) = bearer_token.filter(|t| !t.trim().is_empty()) {
        let expected = Arc::new(token);
        mcp_router = mcp_router.layer(middleware::from_fn_with_state(
            expected,
            require_bearer_auth,
        ));
    }

    Router::new()
        .route(
            "/healthz",
            get(move || {
                let health = health_server.health();
                async move { Json(health) }
            }),
        )
        .merge(mcp_router)
}

/// Runs the Streamable HTTP MCP server on `bind` until Ctrl+C / SIGTERM.
pub async fn run_http(
    server: CalibreMcpServer,
    bind: &str,
    bearer_token: Option<String>,
    allowed_hosts: AllowedHosts,
) -> anyhow::Result<()> {
    let auth_enabled = bearer_token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty());
    let allowed_hosts_for_log = allowed_hosts.clone();
    let app = build_http_router(server, bearer_token, allowed_hosts);

    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("failed to bind HTTP listener on {bind}"))?;

    tracing::info!(
        address = %bind,
        bearer_auth = auth_enabled,
        allowed_hosts = ?allowed_hosts_for_log,
        "listening for Streamable HTTP MCP requests"
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server error")?;
    Ok(())
}

async fn require_allowed_host(
    State(entries): State<Arc<Vec<AllowedHostEntry>>>,
    req: Request,
    next: Next,
) -> Response {
    let mut host_headers = req.headers().get_all(header::HOST).iter();
    let raw_host = match (host_headers.next(), host_headers.next()) {
        // Reject duplicate Host headers.
        (Some(_), Some(_)) => None,
        (Some(value), None) => value.to_str().ok(),
        // HTTP/2 carries the host in `:authority`.
        (None, _) => req
            .uri()
            .authority()
            .map(axum::http::uri::Authority::as_str),
    };

    let allowed = raw_host
        .and_then(parse_host_authority)
        .is_some_and(|(host, port)| entries.iter().any(|entry| entry.matches(&host, port)));

    if allowed {
        next.run(req).await
    } else {
        tracing::warn!(
            host = ?raw_host,
            "rejected request with disallowed or invalid Host header"
        );
        (
            StatusCode::FORBIDDEN,
            "Forbidden: Host header is not allowed",
        )
            .into_response()
    }
}

async fn require_bearer_auth(
    State(expected): State<Arc<String>>,
    req: Request,
    next: Next,
) -> Response {
    let authorized = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(extract_bearer_token)
        .is_some_and(|provided| constant_time_eq(provided.as_bytes(), expected.as_bytes()));

    if authorized {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            Json(serde_json::json!({ "error": "unauthorized" })),
        )
            .into_response()
    }
}

fn extract_bearer_token(header_value: &str) -> Option<&str> {
    let mut parts = header_value.splitn(2, ' ');
    let scheme = parts.next()?;
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
        Some(token)
    } else {
        None
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
