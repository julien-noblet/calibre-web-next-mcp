# AGENTS.md

Instructions and conventions for AI coding agents working in `calibre-web-next-mcp`.

## Project Overview

- **Language & Runtime**: Rust (Edition 2024, MSRV 1.88+), async `tokio`, `rmcp` (official Rust MCP SDK), `axum`, `reqwest` (rustls), `clap`, `tracing`.
- **Services**:
  - **Calibre-Web-NextGen** (`new-usemame/Calibre-Web-NextGen`): K3s ClusterIP `http://calibre-web-automated.calibre.svc.cluster.local:8083`.
  - **Shelfmark** (`calibrain/shelfmark`): K3s ClusterIP `http://calibre-book-downloader.calibre.svc.cluster.local:8084`.
- **Transports**: Dual transport (`stdio` for local IDEs/agents; `http` Streamable HTTP on `/mcp` + `/healthz` for K3s).
- **Important**: Always write logs to `stderr` (`tracing_subscriber`), never `stdout`, so `stdio` JSON-RPC framing is never corrupted.

## Repository Layout

- `src/config.rs` — `clap` CLI + env var configuration (`Config`, `TransportMode`).
- `src/clients/mod.rs` — shared client errors (`ClientError`) and binary payload types (`DownloadedFile`).
- `src/clients/cwng.rs` — `CwngClient` (cookie store, single-flight session+CSRF login & 401/CSRF re-auth, optional Basic Auth fallback).
- `src/clients/shelfmark.rs` — `ShelfmarkClient` (`SHELFMARK_API_KEY` headers + session fallback, `/api/status` health check).
- `src/server.rs` — `CalibreMcpServer` (`rmcp` `#[tool_router]` / `#[tool_handler]` + `ServerHandler`, `ping` & `health` tools).
- `src/transport.rs` — `stdio` and Streamable HTTP (`axum` `/mcp` + `/healthz` + optional `MCP_AUTH_TOKEN` bearer middleware).
- `src/lib.rs` — crate module exports.
- `src/main.rs` — binary entrypoint wiring `Config`, `CalibreMcpServer`, and transport runners.
- `tests/clients_and_transport.rs` — offline HTTP mock tests for both clients and HTTP transport middleware.
- `docs/api-coverage.md` — full upstream API audit and MCP tool-to-issue mapping (#4–#8).
- `devenv.nix` / `devenv.yaml` / `.envrc` — reproducible dev shell (Rust, `treefmt`, `git-hooks`).
- `.github/workflows/ci.yml` — CI checks (`fmt`, `clippy`, `test`).
- `Dockerfile` — multi-stage minimal runtime image (`distroless/cc-debian12:nonroot`).

## Dev & Verification Commands

Run all three before committing or opening a PR:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

With `devenv`:

```bash
devenv --no-tui test
```

## Coding Conventions

- Keep `reqwest` on pure-Rust `rustls` (no OpenSSL dependency) so the distroless Docker build stays self-contained.
- Avoid `rmcp`'s default `chrono` feature (see `Cargo.toml`) to stay clear of `RUSTSEC-2026-0543`.
- Use `thiserror` for typed library/client errors and `anyhow` only at the binary entrypoint.
- Check `docs/api-coverage.md` before implementing any upstream HTTP call — CWNG's `/api/v1` session+CSRF vs Basic Auth allow-list and Shelfmark's `SHELFMARK_API_KEY` header rules are documented there.
- Keep unit tests offline and deterministic (mock HTTP responses when testing clients in Issue #3+).
