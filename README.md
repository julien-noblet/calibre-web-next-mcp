# calibre-web-next-mcp

Rust [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) server built with [`rmcp`](https://crates.io/crates/rmcp) for:

1. **Calibre-Web-NextGen** (`new-usemame/Calibre-Web-NextGen`) — ebook catalog, reading state, ratings, shelves, metadata editing, conversions, and e-reader delivery.
2. **Shelfmark** (`calibrain/shelfmark`) — external book/release search, download queue, history, and requests.

Supports **dual transport**:
- **`stdio`** — for local IDE and coding-agent integrations.
- **`http` (Streamable HTTP)** — for Kubernetes / K3s deployments, with a `/healthz` probe endpoint and `/mcp` MCP endpoint.

## Architecture

```text
MCP Client (IDE / Agent / Remote)
   │
   ├── stdio (local)
   └── Streamable HTTP (/mcp + /healthz)
           │
           ▼
   calibre-web-next-mcp (Rust / rmcp / axum / reqwest)
           ├──▶ Calibre-Web-NextGen (/api/v1, /download, /cover, /opds)
           └──▶ Shelfmark (/api/*)
```

See [docs/api-coverage.md](docs/api-coverage.md) for the complete upstream API audit, authentication details, and MCP tool roadmap (Issues #4–#8).

## Available MCP Tools

### Server Health
- `ping` — Fast liveness check and configured service URLs.
- `health` — Live connectivity and authentication check against configured CWNG and Shelfmark instances.

### Calibre-Web-NextGen — Catalog, Search & Browse (Issue #4)
- `cwng_list_books` — List, search, sort (`new`, `abc`, `ratingdesc`, …), and filter books (author, series, tag, tag path, publisher, language, rating, format, `discover`, `hot`, `unread`, `in_progress`, `favorites`, `archived`).
- `cwng_advanced_search` — Multi-criteria advanced book search (title, author, series, publisher, include/exclude tags & languages, rating range, publication dates, reading status, comments, custom columns).
- `cwng_get_search_options` — Available tags, languages, formats, and custom columns for advanced search.
- `cwng_get_book` — Full book details and metadata by ID.
- `cwng_get_book_cover` — Fetch book cover image as MCP image content (`sm`, `md`, `lg`, `og`).
- `cwng_list_authors`, `cwng_list_series`, `cwng_list_publishers` — Browse taxonomy entities with search, pagination, and minimum count filtering.
- `cwng_list_tags` — List flat tags/categories or the hierarchical tag tree (`hierarchical=true`).
- `cwng_list_languages`, `cwng_list_formats` — List languages and ebook formats with book counts.
- `cwng_list_ratings` — List household or personal (`personal=true`) rating buckets.
- `cwng_list_global_library` — Browse the global library with personal-library membership flags.

### Calibre-Web-NextGen — Reading Status, Ratings, Archiving & Shelves (Issue #5)
- `cwng_set_read_status` — Set reading status (`unread`, `in_progress`, `finished`, `did_not_finish`, `on_hold`).
- `cwng_get_book_rating`, `cwng_set_book_rating` — Get, set (`0`–`10` half-stars × 2), or clear personal book ratings.
- `cwng_get_book_review`, `cwng_set_book_review` — Get, set, or delete personal book reviews.
- `cwng_toggle_archived`, `cwng_toggle_favorite`, `cwng_set_hidden` — Archive/unarchive, favorite/unfavorite, or hide/unhide books.
- `cwng_list_shelves`, `cwng_get_shelf`, `cwng_create_shelf`, `cwng_update_shelf`, `cwng_delete_shelf` — Full shelf CRUD.
- `cwng_get_book_shelves`, `cwng_add_book_to_shelf`, `cwng_remove_book_from_shelf` — Inspect and manage book membership on shelves.
- `cwng_list_magic_shelves`, `cwng_get_magic_shelf`, `cwng_get_magic_shelf_schema`, `cwng_create_magic_shelf`, `cwng_update_magic_shelf`, `cwng_delete_magic_shelf` — Smart (magic) shelf browsing, rule schema, and CRUD.

### Calibre-Web-NextGen — Metadata Editing, Formats & E-Reader Delivery (Issue #6)
- `cwng_get_book_metadata`, `cwng_update_book_metadata` — Inspect and edit book metadata (title, authors, tags, series, publisher, pubdate, languages, rating, comments, identifiers, custom columns, `list_mode`).
- `cwng_metadata_typeahead`, `cwng_extract_isbn_candidates` — Autocomplete existing metadata values and extract ISBN-13 candidates from stored book files.
- `cwng_list_metadata_providers`, `cwng_search_external_metadata` — Query enabled external metadata providers (Google Books, OpenLibrary, etc.).
- `cwng_set_book_cover` — Set a book's cover image from a remote URL or base64-encoded image upload.
- `cwng_convert_book`, `cwng_delete_book`, `cwng_delete_book_format` — Trigger format conversions and delete books or individual formats.
- `cwng_send_to_ereader`, `cwng_list_send_recipients`, `cwng_queue_device_delivery` — Send books to Kindle/e-reader email addresses and queue pull deliveries to registered devices.
- `cwng_rename_tag`, `cwng_delete_tag` — Rename (or merge) and delete tags.

### Calibre-Web-NextGen — Upload/Download, Annotations, Tasks, Stats & Admin (Issue #7)
- `cwng_upload_book`, `cwng_add_book_format`, `cwng_download_book`, `cwng_export_books` — Upload new books or formats (`content_base64` or local `file_path`), download books safely (`output_path`, bounded inline base64, or metadata/URL), and export catalogs as CSV/JSON.
- `cwng_list_annotations`, `cwng_export_annotations`, `cwng_create_annotation`, `cwng_update_annotation`, `cwng_delete_annotation`, `cwng_list_annotation_devices` — Manage and export book annotations/highlights (`md`, `csv`, `json`).
- `cwng_list_custom_columns`, `cwng_get_custom_column_tree`, `cwng_list_custom_column_books` — Browse Calibre custom columns and matching books.
- `cwng_stop_reading`, `cwng_clear_reading_position`, `cwng_get_reading_sources`, `cwng_get_book_bookmark`, `cwng_set_book_bookmark`, `cwng_my_library_membership`, `cwng_batch_my_library` — Reading position, bookmarks, and personal library management.
- `cwng_list_shelf_available_books`, `cwng_reorder_shelf`, `cwng_add_series_to_shelf`, `cwng_set_magic_shelf_kobo_sync`, `cwng_set_magic_shelf_visibility`, `cwng_duplicate_magic_shelf`, `cwng_preview_magic_shelf` — Extended shelf and magic shelf operations.
- `cwng_list_tasks`, `cwng_cancel_task`, `cwng_get_library_stats`, `cwng_list_duplicates`, `cwng_trigger_duplicate_scan`, `cwng_list_notices`, `cwng_dismiss_notice`, `cwng_list_scheduled_jobs`, `cwng_export_cwa_stats_csv` — Background tasks, library stats, duplicates, notices, and CWA jobs/CSV exports.
- `cwng_get_current_user`, `cwng_get_auth_config`, `cwng_get_account`, `cwng_update_account`, `cwng_manage_kobo_sync_token`, `cwng_koreader_devices`, `cwng_device_sleep_screen`, `cwng_admin_list_users`, `cwng_admin_request` — User/account management, Kobo/KOReader device sync, and scoped `/api/v1/admin/*` endpoints.

### Shelfmark — Search, Download Queue, History, Requests & Settings (Issue #8)
Requires `SHELFMARK_URL` (and optionally `SHELFMARK_API_KEY` or `SHELFMARK_USERNAME`/`SHELFMARK_PASSWORD`).

- **Health & Stats**: `shelfmark_health`, `shelfmark_get_stats`
- **Metadata Search (Step 1)**: `shelfmark_list_metadata_providers`, `shelfmark_get_metadata_config`, `shelfmark_get_metadata_field_options`, `shelfmark_search_books`, `shelfmark_get_book_metadata`
- **Release Search & Download Initiation (Step 2)**: `shelfmark_list_release_sources`, `shelfmark_get_release_record`, `shelfmark_search_releases`, `shelfmark_inspect_release`, `shelfmark_queue_download`
- **Queue, Active Downloads & Local Download**: `shelfmark_get_status`, `shelfmark_list_active_downloads`, `shelfmark_get_queue_order`, `shelfmark_set_queue_priority`, `shelfmark_reorder_queue`, `shelfmark_cancel_download`, `shelfmark_retry_download`, `shelfmark_local_download`
- **Activity & History**: `shelfmark_get_activity`, `shelfmark_get_history`, `shelfmark_clear_history`, `shelfmark_dismiss_activity`
- **Requests & Approval Workflow**: `shelfmark_get_request_policy`, `shelfmark_list_requests`, `shelfmark_create_request`, `shelfmark_manage_request`
- **Admin Settings**: `shelfmark_get_settings`, `shelfmark_update_settings`

## Configuration

All flags can be passed via CLI arguments or environment variables:

| CLI Flag | Env Var | Default | Description |
| --- | --- | --- | --- |
| `--transport` | `MCP_TRANSPORT` | `stdio` | Transport mode (`stdio` or `http`) |
| `--http-bind` | `MCP_HTTP_BIND` | `0.0.0.0:8080` | Bind address for `http` mode |
| `--allowed-hosts` | `MCP_ALLOWED_HOSTS` | _(loopback only)_ | Comma-separated allowed HTTP `Host` entries in `http` mode (DNS rebinding protection): hostnames, `host:port`, IP literals, and IPv4/IPv6 CIDRs (e.g. `calibre-mcp.local,192.168.1.0/24,10.42.0.0/16,10.43.0.0/16,10.44.0.0/16`). Bare hostnames/IPs and CIDRs match any port; `host:port` matches only that port; loopback (`localhost`, `127.0.0.1`, `::1`) stays allowed alongside explicit entries. Pass `*` to disable host checking. |
| `--auth-token` | `MCP_AUTH_TOKEN` *(alias `MCP_HTTP_BEARER_TOKEN`)* | _(unset)_ | Optional bearer token protecting `/mcp` in `http` mode (`/healthz` stays open for probes) |
| `--http-timeout-secs` | `MCP_HTTP_TIMEOUT_SECS` | `30` | Upstream HTTP request timeout in seconds |
| `--cwng-url` | `CWNG_URL` | _(unset)_ | Calibre-Web-NextGen base URL (e.g. `http://calibre-web-automated.calibre.svc.cluster.local:8083`). Leave unset to run without CWNG. |
| `--cwng-username` | `CWNG_USERNAME` | _(unset)_ | Calibre-Web-NextGen username |
| `--cwng-password` | `CWNG_PASSWORD` | _(unset)_ | Calibre-Web-NextGen password or app password |
| `--cwng-basic-auth` | `CWNG_BASIC_AUTH` | `false` | Use HTTP Basic Auth instead of Session Cookie + CSRF (allow-listed CWNG endpoints & OPDS only) |
| `--shelfmark-url` | `SHELFMARK_URL` | _(unset)_ | Shelfmark base URL (e.g. `http://calibre-book-downloader.calibre.svc.cluster.local:8084`). Leave unset to run without Shelfmark. |
| `--shelfmark-api-key` | `SHELFMARK_API_KEY` | _(unset)_ | Shelfmark API key (`Authorization: Bearer` + `X-Api-Key`) |
| `--shelfmark-username` | `SHELFMARK_USERNAME` | _(unset)_ | Optional Shelfmark username (session fallback when API key is unset) |
| `--shelfmark-password` | `SHELFMARK_PASSWORD` | _(unset)_ | Optional Shelfmark password (session fallback when API key is unset) |
| — | `RUST_LOG` | `info` | Tracing filter (logs always go to `stderr`) |

## Local `stdio` Usage

Build the binary and point your MCP client at it:

```bash
cargo build --release
```

Example MCP client configuration (Claude Desktop `claude_desktop_config.json`, Antigravity, or any `mcpServers`-compatible client):

```json
{
  "mcpServers": {
    "calibre-web-next": {
      "command": "/path/to/calibre-web-next-mcp",
      "args": ["--transport", "stdio"],
      "env": {
        "CWNG_URL": "http://localhost:8083",
        "CWNG_USERNAME": "admin",
        "CWNG_PASSWORD": "changeme",
        "SHELFMARK_URL": "http://localhost:8084",
        "SHELFMARK_API_KEY": "your-shelfmark-api-key"
      }
    }
  }
}
```

You can also run `stdio` mode directly from the pre-built GHCR image without installing Rust (see [docs/k3s-deployment.md](docs/k3s-deployment.md#local-stdio-via-ghcr-container-no-rust-toolchain-required)).

## Streamable HTTP & K3s Deployment

Run locally over Streamable HTTP:

```bash
MCP_TRANSPORT=http MCP_HTTP_BIND=127.0.0.1:8080 MCP_AUTH_TOKEN=dev-secret cargo run
# Health check:
curl -s http://127.0.0.1:8080/healthz
```

Example remote Streamable HTTP client configuration (Antigravity / generic HTTP MCP client) — the server pod only needs `CWNG_URL` and `SHELFMARK_URL`, while each user's LLM harness supplies their own credentials via HTTP headers (kept invisible to the LLM and cached strictly per user):

```json
{
  "mcpServers": {
    "calibre-web-next": {
      "serverUrl": "https://calibre-mcp.example.com/mcp",
      "headers": {
        "Authorization": "Bearer replace-with-strong-random-token",
        "X-CWNG-Username": "alice",
        "X-CWNG-Password": "your-cwng-password",
        "X-Shelfmark-Api-Key": "your-shelfmark-api-key"
      }
    }
  }
}
```

Supported per-request HTTP auth headers (all optional; fall back to server env vars only when no headers for that service are sent):
- `X-CWNG-Username` + `X-CWNG-Password` (and optional `X-CWNG-Basic-Auth: true`)
- `X-Shelfmark-Api-Key` (or `X-Shelfmark-Username` + `X-Shelfmark-Password`)

For K3s deployment in the `calibre` namespace (`calibre-web-automated:8083` + `calibre-book-downloader:8084`), ready-to-adapt Kustomize manifests live in [`deploy/k3s/`](deploy/k3s/) and the full guide (SealedSecrets / ExternalSecrets / SOPS / Ingress / client examples) is in [docs/k3s-deployment.md](docs/k3s-deployment.md).

## Development

With [devenv](https://devenv.sh/) (recommended):

```bash
devenv --no-tui shell -- cargo test
devenv --no-tui test
```

Or directly with a local Rust 1.88+ toolchain:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Container Images (GHCR)

Multi-arch (`linux/amd64`, `linux/arm64`) OCI images are published to GitHub Container Registry:

```bash
docker pull ghcr.io/julien-noblet/calibre-web-next-mcp:latest
docker run --rm -p 8080:8080 \
  -e MCP_AUTH_TOKEN=replace-with-strong-random-token \
  -e CWNG_URL=http://host.docker.internal:8083 \
  -e SHELFMARK_URL=http://host.docker.internal:8084 \
  ghcr.io/julien-noblet/calibre-web-next-mcp:latest
```

To build locally:

```bash
docker build -t calibre-web-next-mcp:local .
```
