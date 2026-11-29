# syntax=docker/dockerfile:1

FROM rust:1-slim-bookworm AS builder
WORKDIR /app

# aws-lc-sys (used by reqwest's rustls backend) requires cmake at build time.
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*

# Cache dependencies separately from application sources.
COPY Cargo.toml Cargo.lock ./
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    mkdir -p src \
    && echo 'pub fn _stub() {}' > src/lib.rs \
    && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked \
    && rm -rf src

COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    touch src/lib.rs src/main.rs \
    && cargo build --release --locked

FROM gcr.io/distroless/cc-debian12:nonroot AS runtime

LABEL org.opencontainers.image.title="calibre-web-next-mcp" \
      org.opencontainers.image.description="Rust MCP server for Calibre-Web-NextGen and Shelfmark (stdio & Streamable HTTP)" \
      org.opencontainers.image.source="https://github.com/julien-noblet/calibre-web-next-mcp" \
      org.opencontainers.image.licenses="MIT"

COPY --from=builder /app/target/release/calibre-web-next-mcp /usr/local/bin/calibre-web-next-mcp

ENV MCP_TRANSPORT=http \
    MCP_HTTP_BIND=0.0.0.0:8080 \
    RUST_LOG=info

EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/calibre-web-next-mcp"]
