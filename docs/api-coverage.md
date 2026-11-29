# Upstream API Coverage & MCP Tool Mapping

Comprehensive API audit of **Calibre-Web-NextGen** (`new-usemame/Calibre-Web-NextGen`) and **Shelfmark** (`calibrain/shelfmark`), audited against upstream `main` branches for Milestone M1 (Issue #2).

## 1. Cluster Topology

| Service | Upstream Repo | Container Image | ClusterIP Service |
| --- | --- | --- | --- |
| **Calibre-Web-NextGen (CWNG)** | `new-usemame/Calibre-Web-NextGen` | `ghcr.io/new-usemame/calibre-web-nextgen` | `http://calibre-web-automated.calibre.svc.cluster.local:8083` |
| **Shelfmark** | `calibrain/shelfmark` | `ghcr.io/calibrain/shelfmark` | `http://calibre-book-downloader.calibre.svc.cluster.local:8084` |

---

## 2. Authentication Mechanisms

### 2.1 Calibre-Web-NextGen

CWNG exposes a modern versioned JSON REST API under **`/api/v1`** (`cps/api/__init__.py`) alongside legacy web/AJAX routes (`/download/*`, `/cover/*`, `/magicshelf/*`, `/cwa-*`) and OPDS (`/opds/*`).

| Mechanism | Scope | Details |
| --- | --- | --- |
| **Session Cookie + CSRF Token** *(Recommended for MCP server)* | Full `/api/v1/*` and all legacy routes | 1. `GET /api/v1/auth/csrf` → returns `{"csrf_token": "..."}` and sets session cookie.<br>2. `POST /api/v1/auth/login` with JSON `{"username", "password", "remember": true}` and header `X-CSRFToken: <token>`.<br>3. All state-changing requests (`POST`, `PUT`, `PATCH`, `DELETE`) send the session cookie + `X-CSRFToken` header.<br>4. Do **not** send a cross-site `Origin`/`Referer` header (`_reject_cross_site_mutation` allows requests omitting `Origin`/`Referer`).<br>5. **Rate limit**: `POST /api/v1/auth/login` is rate-limited to **3/minute** and **40/day** per `(IP, username)`. The HTTP client must persist/reuse the session cookie and only re-authenticate on `401`. |
| **HTTP Basic Auth** (account password or per-user App Password) | OPDS (`/opds/*`) + explicit `/api/v1` allow-list only | No CSRF token required. Works on:<br>- **16 Read endpoints**: `/auth/me`, `/books`, `/books/<id>`, `/library/global`, `/authors`, `/series`, `/tags`, `/tags/tree`, `/publishers`, `/languages`, `/ratings`, `/formats`, `/shelves`, `/shelves/<id>`, `/books/<id>/shelves`, `/tasks`.<br>- **4 Write endpoints**: `POST /books/<id>/read-status`, `POST /books/<id>/read`, `POST /books/<id>/archived`, `POST /books/<id>/convert`.<br>- **Caveat**: Native Basic reads must **not** send `X-CWNG-Client` or `Sec-Fetch-Site`; Basic writes must **not** send `X-CSRFToken`. |
| **Reverse Proxy Header Login** | All routes (if enabled) | Uses configured reverse-proxy user header when `config_allow_reverse_proxy_header_login` is enabled. |
| **Anonymous Browsing** | Read-only subset (if `config_anonbrowse == 1`) | Unauthenticated guest access to public catalog reads; personal mutations return `401`/`403`. |

> **Recommendation for Issue #3**: Use **Session Cookie + CSRF** as the primary auth flow in `CwngClient` (falling back to HTTP Basic Auth only if explicitly configured or for OPDS). On any `401` or CSRF failure, refresh `/api/v1/auth/csrf` and re-login once with a single-flight lock so concurrent tool calls never trip the `3/min` login rate limit.

### 2.2 Shelfmark

Shelfmark's entire frontend is driven by a JSON REST API under **`/api/*`**.

| Mechanism | Scope | Details |
| --- | --- | --- |
| **Admin API Key (`SHELFMARK_API_KEY`)** *(Recommended for MCP server)* | All `/api/*` endpoints | Send via `Authorization: Bearer <key>` **or** `X-Api-Key: <key>`. Authenticates as the first admin user in Shelfmark's DB. Ignores cookies and never sets cookies; no CSRF needed.<br>- **Caveat**: `/api/auth/check` ignores API keys (browser session only) — use `GET /api/status` or `GET /api/health` to verify connectivity/auth.<br>- **Caveat**: If no admin user exists in DB (e.g., fresh OIDC-only install), routes requiring a user row (`requests`, `activity`) return `403`. |
| **Read-Only API Key (`SHELFMARK_API_KEY_READONLY`)** | `GET /api/stats` only | Every other path returns `403 {"error": "This API key is read-only"}`. |
| **Session Cookie Login** | All `/api/*` endpoints (per user role) | `POST /api/auth/login` with JSON `{"username", "password", "remember_me": true}` sets a session cookie. Used as fallback if `SHELFMARK_API_KEY` is unset. |
| **No Auth (`AUTH_METHOD=none`)** | All `/api/*` endpoints | Open access when Shelfmark runs with authentication disabled. |
| **WebSockets** | Live activity updates | Does **not** accept API keys — poll `GET /api/status` or `GET /api/activity/snapshot` instead. |

---

## 3. Calibre-Web-NextGen Endpoint Inventory

### 3.1 Health & Authentication (`/api/v1`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/v1/health` | — | `{"status": "ok", "api": "v1"}` | Public |
| `GET` | `/api/v1/auth/csrf` | — | `{"csrf_token": "..."}` | Public |
| `GET` | `/api/v1/auth/config` | — | `{instance_name, public_registration, mail_configured, standard_login_disabled, oauth_providers, remote_login}` | Public |
| `GET` | `/api/v1/auth/me` | — | Serialized user + `{features, acquisition_access, instance_name, catalog, display, support}` | Session / Basic / Anon |
| `POST` | `/api/v1/auth/login` | JSON `{username, password, remember?}` | Same as `/auth/me` + sets session cookie | Public (rate-limited: 3/min, 40/day) |
| `POST` | `/api/v1/auth/logout` | — | `204 No Content` | Public |
| `POST` | `/api/v1/auth/magic-link/start` | — | `{token, verify_url, qrcode, expires_in_minutes}` | Public (if enabled) |
| `POST` | `/api/v1/auth/magic-link/poll` | JSON `{token}` | `{status: "not_verified"\|"success"\|"expired"\|"not_found", user?}` | Public (if enabled) |
| `POST` | `/api/v1/auth/register` | JSON `{email, name}` | `{ok, message}` | Public (if `public_reg`) |
| `POST` | `/api/v1/auth/forgot` | JSON `{username}` | `{ok, message}` | Public |

### 3.2 Catalog, Search & Book Details (`/api/v1`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/v1/books` | Query: `page`, `per_page`, `sort` (`new`, `old`, `abc`, `zyx`, `authaz`, `authza`, `pubnew`, `pubold`, `seriesasc`, `seriesdesc`, `ratingdesc`, `ratingasc`, `hotdesc`, custom), `search`, `author` (id), `series` (id), `tag` (id), `tag_path`, `publisher` (id), `language` (code), `rating` (id), `personal_rating`, `format`, `filter` (`read`, `unread`, `in_progress`, `did_not_finish`, `on_hold`, `favorites`, `rated`, `archived`, `discover`, `hot`), `show_hidden` (bool), `select_all` (bool) | `{items: [BookSummary], page, per_page, total, sort, ...}` | Session / Basic / Anon |
| `GET` | `/api/v1/library/global` | Query: `page`, `per_page`, `sort`, `search`, `filter` (`all` \| `not_in_my_library`) | `{items: [BookSummary + in_my_library], page, per_page, total, library_mode, filter}` | Session / Basic (`role_browse_global`) |
| `GET` | `/api/v1/books/<int:book_id>` | — | Detailed book object (`id`, `title`, `authors`, `series`, `series_index`, `tags`, `publishers`, `languages`, `identifiers`, `comments`, `formats`, `rating`, `personal_rating`, `read`, `read_status`, `in_progress`, `archived`, `favorited`, `hidden`, `in_my_library`, `annotation_count`, `convert_options`, `kosync_progress`, custom columns) | Session / Basic / Anon |
| `POST` | `/api/v1/books/export` | JSON export spec (`format`, `book_ids` / filter) | Streamed CSV/JSON export with `X-Export-Count` header | Session |
| `GET` | `/api/v1/search/options` | — | `{tags, languages, formats, custom_columns, ...}` | Session / Anon |
| `POST` | `/api/v1/search/advanced` | JSON multi-criteria filter (`title`, `author`, `publisher`, `series`, `include_tag`, `exclude_tag`, `include_language`, `exclude_language`, `rating_low`, `rating_high`, `publishstart`, `publishend`, `read_status`, `comments`, custom columns, `page`, `per_page`, `sort`) | `{items: [BookSummary], page, per_page, total}` | Session / Anon |

### 3.3 Browse & Taxonomy (`/api/v1`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/v1/authors` | Query: `q`, `limit` (1–500), `offset`, `min_count` | `{items: [{id, name, count}], total?, unfiltered_total?, next_offset?}` | Session / Basic / Anon |
| `GET` | `/api/v1/series` | Query: `q`, `limit`, `offset`, `min_count` | `{items: [{id, name, count}], total?, next_offset?}` | Session / Basic / Anon |
| `GET` | `/api/v1/publishers` | Query: `q`, `limit`, `offset`, `min_count` | `{items: [{id, name, count}], total?, next_offset?}` | Session / Basic / Anon |
| `GET` | `/api/v1/tags` | — | `{items: [{id, name, count}]}` | Session / Basic / Anon |
| `GET` | `/api/v1/tags/tree` | — | `{hierarchical: bool, items: [...]}` | Session / Basic / Anon |
| `POST` | `/api/v1/tags/<int:tag_id>` | JSON `{name, merge?: bool}` | `{id, name, merged?, books?}` (409 with `conflict` if exists and `merge != true`) | Session + `role_edit` |
| `DELETE` | `/api/v1/tags/<int:tag_id>` | — | `{id, name, deleted: true, books}` | Session + `role_edit` |
| `GET` | `/api/v1/languages` | — | `{items: [{id: lang_code, name, count}]}` | Session / Basic / Anon |
| `GET` | `/api/v1/ratings` | — | `{items: [{id, name: "5★", count}]}` | Session / Basic / Anon |
| `GET` | `/api/v1/personal-ratings` | — | `{items: [{id: 0..10, name, count}]}` | Session |
| `GET` | `/api/v1/formats` | — | `{items: [{id: "EPUB", name: "EPUB", count}]}` | Session / Basic / Anon |
| `GET` | `/api/v1/columns` | — | Custom column definitions | Session / Anon |
| `GET` | `/api/v1/columns/<int:col_id>/tree` | — | Hierarchical values for custom column | Session / Anon |
| `GET` | `/api/v1/columns/<int:col_id>/books` | Query: `value`, `page`, `per_page`, `sort` | Paginated books matching custom column value | Session / Anon |

### 3.4 Reading Status, Ratings, Reviews & Personal Library (`/api/v1`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `POST` | `/api/v1/books/<int:book_id>/read` | JSON `{read: bool}` | `{read: bool}` | Session / Basic |
| `POST` | `/api/v1/books/<int:book_id>/read-status` | JSON `{status: "unread"\|"finished"\|"in_progress"\|"did_not_finish"\|"on_hold"}` | `{read_status, read, in_progress}` | Session / Basic |
| `POST` | `/api/v1/books/<int:book_id>/stop-reading` | — | Resets in-progress state | Session |
| `POST` | `/api/v1/books/<int:book_id>/clear-position` | — | Clears synced reading position | Session |
| `GET` / `PUT` / `DELETE` | `/api/v1/books/<int:book_id>/rating` | `PUT` JSON `{rating: 0..10}` (half-stars × 2) | `{personal_rating: int\|null}` | Session |
| `GET` / `PUT` / `DELETE` | `/api/v1/books/<int:book_id>/review` | `PUT` JSON `{review: string}` | `{review, updated_at}` | Session |
| `POST` | `/api/v1/books/<int:book_id>/archived` | — (toggles archive state) | `{archived: bool}` | Session / Basic |
| `POST` | `/api/v1/books/<int:book_id>/favorite` | — (toggles favorite state) | `{favorited: bool}` | Session |
| `POST` | `/api/v1/books/<int:book_id>/hidden` | JSON `{hidden?: bool}` | `{hidden: bool}` | Session |
| `GET` / `PUT` / `DELETE` | `/api/v1/books/<int:book_id>/my-library` | — | Personal library membership status | Session |
| `POST` | `/api/v1/books/my-library/batch` | JSON `{action: "add"\|"remove", book_ids: [int]}` | Batch membership result | Session |
| `GET` / `POST` | `/api/v1/books/<int:book_id>/bookmark` | `POST` JSON `{format, bookmark}` | Bookmark location | Session |
| `GET` | `/api/v1/books/<int:book_id>/reading-sources` | — | Synced reading progress sources | Session |

### 3.5 Shelves & Smart (Magic) Shelves

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/v1/shelves` | — | `{items: [{id, name, is_public, is_owner, book_count, ...}]}` | Session / Basic / Anon |
| `POST` | `/api/v1/shelves` | JSON `{name, is_public?: bool}` | Created shelf object | Session |
| `GET` | `/api/v1/shelves/<int:shelf_id>` | Query: `page`, `per_page`, `sort` | Shelf metadata + paginated `{items: [BookSummary], page, per_page, total}` | Session / Basic / Anon |
| `POST` | `/api/v1/shelves/<int:shelf_id>` | JSON `{name, is_public?: bool}` | Updated shelf object | Session (owner/admin) |
| `POST` | `/api/v1/shelves/<int:shelf_id>/delete` | — | `{deleted: true}` / `204` | Session (owner/admin) |
| `GET` | `/api/v1/books/<int:book_id>/shelves` | — | Shelves containing `book_id` | Session / Basic |
| `GET` | `/api/v1/shelves/<int:shelf_id>/available-books` | Query: `q`, `page` | Books eligible to add to shelf | Session |
| `POST` | `/api/v1/shelves/<int:shelf_id>/books/<int:book_id>` | — | Adds book to shelf | Session |
| `POST` | `/api/v1/shelves/<int:shelf_id>/books/<int:book_id>/delete` | — | Removes book from shelf | Session |
| `POST` | `/api/v1/shelves/<int:shelf_id>/order` | JSON `{order: [book_id, ...]}` | Updates custom shelf ordering | Session |
| `POST` | `/api/v1/shelves/<int:shelf_id>/series/<int:series_id>` | — | Adds entire series to shelf | Session |
| `GET` | `/api/v1/magicshelves` | Query: `manage=1` (include hidden) | `{items: [{id, name, icon, is_public, is_owner, is_system, kobo_sync, is_hidden, ...}]}` | Session / Anon |
| `GET` | `/api/v1/magicshelves/rule-schema` | — | Field/operator rule schema | Session |
| `GET` | `/api/v1/magicshelf/<int:shelf_id>` | Query: `page`, `per_page`, `sort`, `select_all` | Shelf metadata + `rules` + paginated `{items, page, per_page, total}` | Session / Anon |
| `POST` | `/api/v1/magicshelf/<int:shelf_id>/kobo-sync` | JSON `{kobo_sync: bool}` | `{id, kobo_sync, warning?}` | Session (owner) |
| `POST` | `/api/v1/magicshelves/<int:shelf_id>/visibility` | JSON `{visible: bool}` | `{id, is_hidden}` | Session |
| `POST` | `/magicshelf` *(legacy)* | Form/JSON `{name, icon, rules, is_public, kobo_sync}` | Creates magic shelf (HTML redirect or JSON; see Caveats) | Session |
| `POST` | `/magicshelf/<int:shelf_id>/edit` *(legacy)* | Form/JSON `{name, icon, rules, is_public, kobo_sync}` | Updates magic shelf | Session (owner) |
| `POST` | `/magicshelf/<int:shelf_id>/delete` *(legacy)* | — | Deletes magic shelf | Session (owner) |
| `POST` | `/magicshelf/<int:shelf_id>/duplicate` *(legacy)* | — | Duplicates magic shelf | Session |
| `POST` | `/magicshelf/preview` *(legacy)* | JSON `{rules}` | Preview matching book count/sample | Session |

### 3.6 Metadata Editing, Format Conversion, Covers & E-Reader Delivery (`/api/v1`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/v1/books/<int:book_id>/metadata` | — | Editable metadata form snapshot | Session + `role_edit` |
| `POST` | `/api/v1/books/<int:book_id>/metadata` | JSON `{title?, authors?, tags?, series?, series_index?, publisher?, pubdate?, languages?, rating?, comments?, identifiers?: [{type, val}], custom_column_<id>?, list_mode?: "replace"\|"add"\|"remove"}` | Updated metadata + optional `{errors}` | Session + `role_edit` |
| `GET` | `/api/v1/metadata/typeahead/<field>` | Path: `tags`\|`authors`\|`series`\|`publishers`\|`languages`; Query: `q` | `{field, suggestions: [string]}` | Session + `role_edit` |
| `POST` | `/api/v1/books/<int:book_id>/isbn-candidates` | — | Extracted ISBN-13 candidates from stored files | Session + `role_edit` |
| `POST` | `/api/v1/books/<int:book_id>/convert` | JSON `{from: "AZW3", to: "EPUB"}` | `{ok: true, message, task_id}` | Session / Basic + `role_edit` |
| `POST` | `/api/v1/books/<int:book_id>/cover` | Multipart `file` **or** JSON `{url}` | Updated cover metadata | Session + `role_edit` |
| `POST` | `/api/v1/books/<int:book_id>/delete` | — | Deletes entire book & files | Session + `role_delete_books` |
| `POST` | `/api/v1/books/<int:book_id>/formats/<fmt>/delete` | — | Deletes single format from book | Session + `role_delete_books` |
| `POST` | `/api/v1/books/<int:book_id>/send` | JSON `{format, convert?: bool, emails?: "a@x,b@y"}` | `{ok: true, message}` | Session + `role_download` |
| `GET` | `/api/v1/send-recipients` | — | `{others: [{id, name, emails}]}` (admin only; empty for non-admin) | Session |
| `POST` | `/api/v1/books/<int:book_id>/device-deliveries` | JSON `{device: "<public_id>"}` | Queues pull delivery to registered e-reader | Session + `role_download` |
| `POST` | `/metadata/search` *(legacy JSON)* | Form/JSON `{query, locale?}` | External metadata search results from enabled providers | Session |
| `GET` | `/metadata/provider` *(legacy JSON)* | — | Configured external metadata providers | Session |

### 3.7 Upload, Download, Covers, Tasks, Stats & Duplicates

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `POST` | `/api/v1/upload` | Multipart `file` (one or more) | `{queued: [filename], errors: [{filename, error}]}` | Session + `role_upload` |
| `POST` | `/api/v1/books/<int:book_id>/formats` | Multipart `file` | Queues additional format for existing book | Session + `role_upload` |
| `GET` | `/download/<int:book_id>/<book_format>` | Optional `/<anyname>` suffix | Binary book file download | Session + `role_download` |
| `GET` | `/cover/<int:book_id>` | Optional `/<resolution>` (`sm`, `md`, `lg`, `og`) | Binary cover image (`image/jpeg`) | Session / Anon |
| `GET` | `/api/v1/tasks` | — | `{items: [TaskStatus]}` (own tasks, or all for admin) | Session / Basic |
| `POST` | `/api/v1/tasks/<task_id>/cancel` | — | `204 No Content` | Session (owner/admin) |
| `GET` | `/api/v1/about` | — | `{counts: {books, authors, categories, series}, versions: {...}}` (`versions` admin-only) | Session / Anon |
| `GET` | `/api/v1/duplicates` | — | Detected duplicate book groups | Session |
| `POST` | `/api/v1/duplicates/scan` | — | Triggers background duplicate scan | Session |
| `GET` | `/api/v1/notices` | — | User notices/banners | Session |
| `POST` | `/api/v1/notices/<int:notice_id>/dismiss` | — | Dismisses a notice | Session |
| `GET` | `/cwa-scheduled/upcoming` *(legacy JSON)* | — | Upcoming scheduled CWA jobs | Session (admin) |
| `GET` | `/cwa-stats-export-csv/<tab_name>` *(legacy)* | — | CSV export of CWA enforcement/import/conversion stats | Session (admin) |

### 3.8 Annotations, Account, Devices, OPDS & Other Domains

- **Annotations (`/annotations/*`, `/api/annotations/*`)**:
  - `GET /annotations/<book_id>/data.json` (JSON list of annotations), `GET /annotations/<book_id>/export.{md,csv,json}`, `POST /annotations/<book_id>`, `PATCH/DELETE /annotations/<book_id>/<annotation_id>`, `GET /api/annotations/devices`.
- **Account (`/api/v1/account/*`)**:
  - `GET /api/v1/account`, `POST /api/v1/account/{profile,password,preferences,sidebar,library-mode,app-passwords}`.
- **Kobo & KOReader (`/api/v1/account/kobo-sync-token`, `/api/v1/devices/koreader/*`, `/kobo/*`, `/kosync/*`)**:
  - Token pairing, full-sync trigger, device sleep screens (`/api/v1/devices/<public_id>/sleep-screen`).
- **OPDS (`/opds/*`)**:
  - Atom XML catalog feeds protected by HTTP Basic Auth (`/opds`, `/opds/new`, `/opds/search`, `/opds/author`, `/opds/series`, `/opds/category`, `/opds/shelfindex`, `/opds/magicshelfindex`, `/opds/download/<id>/<fmt>/`, `/opds/cover/<id>`, `/opds/stats`).
- **Admin (`/api/v1/admin/*`)**:
  - Users CRUD, server config, mail settings, security settings, reader fonts, value maps, acquisition connections/jobs, cover flags, ingest folder labels.

---

## 4. Shelfmark Endpoint Inventory

### 4.1 System, Health & Auth (`/api/*`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/health` | — | `{status: "ok", ...}` | Public |
| `GET` | `/api/config` | — | Frontend runtime config (enabled providers, sources, auth mode, content types, features) | Public / Auth |
| `GET` | `/api/stats` | — | Counts: books added (7d/30d by format), queue counts, requests by outcome, failures (7d) | Admin / `SHELFMARK_API_KEY` / `SHELFMARK_API_KEY_READONLY` |
| `POST` | `/api/auth/login` | JSON `{username, password, remember_me?}` | `{success, user}` + session cookie | Public |
| `POST` | `/api/auth/logout` | — | `{success}` | Session |
| `GET` | `/api/auth/check` | — | Session auth status (**ignores API key**) | Public |
| `GET` / `PUT` | `/api/users/me` | `PUT` JSON profile/preferences | Current user settings | Auth |
| `GET` | `/api/users/me/edit-context` | — | Editable self-user fields | Auth |

### 4.2 Metadata Search & Book Lookup (`/api/metadata/*`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/metadata/providers` | — | Configured & available metadata providers (Hardcover, OpenLibrary, Google Books, etc.) | Auth |
| `GET` | `/api/metadata/config` | — | Active metadata provider configuration & search fields | Auth |
| `GET` | `/api/metadata/search` | Query: `query` (required), `provider` (optional), `content_type` (`ebook`\|`audiobook`, default `ebook`), `limit` (default 40, max 100), `page` (default 1), `sort` (`relevance`, `popularity`, `rating`, `newest`, `oldest`), plus provider-specific dynamic fields | `{books: [{provider, provider_id, title, authors, cover_url, publish_year, isbn, ...}], page, has_more, provider}` | Auth |
| `GET` | `/api/metadata/field-options` | Query: `provider`, `field` | Dynamic options for provider search fields | Auth |
| `GET` | `/api/metadata/book/<provider>/<book_id>` | — | Full book metadata from provider | Auth |
| `GET` / `PUT` | `/api/metadata/book/<provider>/<book_id>/targets` | `PUT` JSON target list state | External list/target sync state (e.g. Hardcover lists) | Auth |
| `POST` | `/api/metadata/book/<provider>/targets/batch` | JSON `{book_ids: [...]}` | Batch target states | Auth |

### 4.3 Release Search & Download Initiation (`/api/releases*`, `/api/release-sources*`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/release-sources` | — | Available/enabled release sources (`direct_download`, `prowlarr`, `jackett`, `newznab`, `irc`, `slskd`, `webshare`, etc.) | Auth |
| `GET` | `/api/release-sources/<source_name>/records/<path:record_id>` | — | Raw record details from a release source | Auth |
| `GET` | `/api/releases` | Query: `provider` (required unless manual/source browse), `book_id` (required), `source` (optional, default all), `content_type` (`ebook`\|`audiobook`), `languages`, `manual_query`, `indexers`, `expand_search` (bool) | `{releases: [{source, source_id, title, format, size, language, seeders?, extra, ...}], sources, errors?}` | Auth |
| `POST` | `/api/releases/inspect` | JSON release payload | Detailed inspection of a release before download | Auth |
| `POST` | `/api/releases/download` | JSON release object (`source` and `source_id` required, plus `title`, `format?`, `size?`, `content_type?`, `priority?`, `extra?`, `request_id?`, `on_behalf_of_user_id?`) | `{status: "queued", priority}` | Auth (subject to request policy) |

### 4.4 Download Queue, Active Downloads & Local Download (`/api/status`, `/api/queue/*`, `/api/download/*`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/status` | — | Full download status snapshot: `queued`, `downloading`, `complete`, `error`, `cancelled`, `locating`, `resolving` buckets | Auth |
| `GET` | `/api/downloads/active` | — | Active downloads list with progress | Auth |
| `GET` | `/api/queue/order` | — | Ordered list of queued book IDs and priorities | Auth |
| `PUT` | `/api/queue/<path:book_id>/priority` | JSON `{priority: int}` | Updated queue priority | Auth |
| `POST` | `/api/queue/reorder` | JSON `{order: [book_id, ...]}` | Reordered queue | Auth |
| `DELETE` | `/api/download/<path:book_id>/cancel` | — | Cancels active or queued download | Auth |
| `POST` | `/api/download/<path:book_id>/retry` | — | Retries a failed/cancelled download | Auth |
| `GET` | `/api/localdownload` | Query: `id` | Downloads completed file locally (when browser-download mode is enabled) | Auth |
| `GET` | `/api/covers/<cover_id>` | — | Cached cover image | Auth |

### 4.5 Activity & Download History (`/api/activity/*`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/activity/snapshot` | — | Combined active downloads, recent completions, requests, and dismissals | Auth |
| `GET` | `/api/activity/history` | Query: `limit`, `offset`, `status`, `search` | Paginated download history records | Auth |
| `DELETE` | `/api/activity/history` | — | Clears download history | Auth |
| `POST` | `/api/activity/dismiss` | JSON `{item_type, item_key}` | Dismisses an activity item | Auth |
| `POST` | `/api/activity/dismiss-many` | JSON `{items: [...]}` | Bulk dismisses activity items | Auth |

### 4.6 Requests & Approval Workflow (`/api/requests*`, `/api/admin/requests*`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/request-policy` | — | Effective download vs request policy for current user | Auth |
| `GET` | `/api/requests` | Query: `status`, `limit`, `offset` | Current user's book requests | Auth |
| `POST` | `/api/requests` | JSON book/release request payload | Created request | Auth |
| `POST` | `/api/requests/batch` | JSON `{requests: [...]}` | Batch-created requests | Auth |
| `DELETE` | `/api/requests/<int:request_id>` | — | Cancels own pending request | Auth |
| `GET` | `/api/admin/requests` | Query: `status`, `limit`, `offset` | All user requests | Admin |
| `GET` | `/api/admin/requests/count` | — | Pending request count | Admin |
| `POST` | `/api/admin/requests/<int:request_id>/fulfil` | JSON release payload (optional) | Approves & queues download for request | Admin |
| `POST` | `/api/admin/requests/<int:request_id>/reject` | JSON `{note?}` | Rejects request | Admin |
| `POST` | `/api/admin/requests/<int:request_id>/reopen` | — | Reopens rejected/failed request | Admin |

### 4.7 Settings, Onboarding & Admin (`/api/settings*`, `/api/admin/*`)

| Method | Path | Params / Body | Response Shape | Auth / Role |
| --- | --- | --- | --- | --- |
| `GET` | `/api/settings` | — | All settings tabs & schemas | Admin |
| `GET` | `/api/settings/<tab_name>` | — | Settings values & field definitions for a tab | Admin |
| `PUT` | `/api/settings/<tab_name>` | JSON key/value updates | Updated settings | Admin |
| `POST` | `/api/settings/<tab_name>/action/<action_key>` | JSON params | Runs settings tab action (e.g. test connection) | Admin |
| `GET` / `POST` | `/api/admin/users`, `/api/admin/users/<id>` | User CRUD + `POST /api/admin/users/sync-cwa` | User management | Admin |
| `GET` | `/api/admin/download-defaults`, `/api/admin/settings/overrides-summary` | — | Global download defaults & per-user overrides | Admin |
| `GET` / `POST` | `/api/onboarding`, `/api/onboarding/skip` | — | First-run onboarding wizard | Admin |

---

## 5. Proposed MCP Tool Mapping (Issues #4–#8)

Tool naming convention: `<service>_<action>` (`cwng_*` for Calibre-Web-NextGen, `shelfmark_*` for Shelfmark), keeping tool names unambiguous across both services.

### Issue #4 — CWNG: Catalog Browsing, Search & Book Details

| Proposed MCP Tool | Upstream Endpoint(s) | Key Inputs |
| --- | --- | --- |
| `cwng_list_books` | `GET /api/v1/books` | `page`, `per_page`, `sort`, `search`, `author`, `series`, `tag`, `publisher`, `language`, `rating`, `personal_rating`, `format`, `filter`, `show_hidden` |
| `cwng_advanced_search` | `POST /api/v1/search/advanced` | `title`, `author`, `series`, `publisher`, `include_tags`, `exclude_tags`, `include_languages`, `rating_low`, `rating_high`, `read_status`, `page`, `per_page`, `sort` |
| `cwng_get_book` | `GET /api/v1/books/<id>` | `book_id` |
| `cwng_get_book_cover` | `GET /cover/<id>/<resolution>` | `book_id`, `resolution?` (`sm`\|`md`\|`lg`\|`og`) |
| `cwng_list_authors` | `GET /api/v1/authors` | `q?`, `limit?`, `offset?`, `min_count?` |
| `cwng_list_series` | `GET /api/v1/series` | `q?`, `limit?`, `offset?`, `min_count?` |
| `cwng_list_tags` | `GET /api/v1/tags`, `GET /api/v1/tags/tree` | `hierarchical?: bool` |
| `cwng_list_publishers` | `GET /api/v1/publishers` | `q?`, `limit?`, `offset?`, `min_count?` |
| `cwng_list_languages` | `GET /api/v1/languages` | — |
| `cwng_list_formats` | `GET /api/v1/formats` | — |
| `cwng_list_ratings` | `GET /api/v1/ratings`, `GET /api/v1/personal-ratings` | `personal?: bool` |
| `cwng_list_global_library` | `GET /api/v1/library/global` | `page?`, `per_page?`, `sort?`, `search?`, `filter?` |

### Issue #5 — CWNG: Reading Status, Ratings, Archiving & Shelves

| Proposed MCP Tool | Upstream Endpoint(s) | Key Inputs |
| --- | --- | --- |
| `cwng_set_read_status` | `POST /api/v1/books/<id>/read-status` | `book_id`, `status` (`unread`\|`in_progress`\|`finished`\|`did_not_finish`\|`on_hold`) |
| `cwng_get_book_rating` | `GET /api/v1/books/<id>/rating` | `book_id` |
| `cwng_set_book_rating` | `PUT /api/v1/books/<id>/rating`, `DELETE /api/v1/books/<id>/rating` | `book_id`, `rating` (`0..10` or `null` to clear) |
| `cwng_get_book_review` | `GET /api/v1/books/<id>/review` | `book_id` |
| `cwng_set_book_review` | `PUT /api/v1/books/<id>/review`, `DELETE /api/v1/books/<id>/review` | `book_id`, `review` (`string` or `null` to delete) |
| `cwng_toggle_archived` | `POST /api/v1/books/<id>/archived` | `book_id` |
| `cwng_toggle_favorite` | `POST /api/v1/books/<id>/favorite` | `book_id` |
| `cwng_set_hidden` | `POST /api/v1/books/<id>/hidden` | `book_id`, `hidden?: bool` |
| `cwng_list_shelves` | `GET /api/v1/shelves` | — |
| `cwng_get_shelf` | `GET /api/v1/shelves/<id>` | `shelf_id`, `page?`, `per_page?`, `sort?` |
| `cwng_create_shelf` | `POST /api/v1/shelves` | `name`, `is_public?: bool` |
| `cwng_update_shelf` | `POST /api/v1/shelves/<id>` | `shelf_id`, `name`, `is_public?: bool` |
| `cwng_delete_shelf` | `POST /api/v1/shelves/<id>/delete` | `shelf_id` |
| `cwng_add_book_to_shelf` | `POST /api/v1/shelves/<shelf_id>/books/<book_id>` | `shelf_id`, `book_id` |
| `cwng_remove_book_from_shelf` | `POST /api/v1/shelves/<shelf_id>/books/<book_id>/delete` | `shelf_id`, `book_id` |
| `cwng_list_magic_shelves` | `GET /api/v1/magicshelves` | `include_hidden?: bool` |
| `cwng_get_magic_shelf` | `GET /api/v1/magicshelf/<id>` | `shelf_id`, `page?`, `per_page?`, `sort?` |
| `cwng_get_magic_shelf_schema` | `GET /api/v1/magicshelves/rule-schema` | — |
| `cwng_create_magic_shelf` | `POST /magicshelf` | `name`, `rules`, `icon?`, `is_public?`, `kobo_sync?` |
| `cwng_update_magic_shelf` | `POST /magicshelf/<id>/edit` | `shelf_id`, `name`, `rules`, `icon?`, `is_public?`, `kobo_sync?` |
| `cwng_delete_magic_shelf` | `POST /magicshelf/<id>/delete` | `shelf_id` |

### Issue #6 — CWNG: Metadata Editing, Format Conversion & E-Reader Delivery

| Proposed MCP Tool | Upstream Endpoint(s) | Key Inputs |
| --- | --- | --- |
| `cwng_update_book_metadata` | `POST /api/v1/books/<id>/metadata` | `book_id`, `title?`, `authors?`, `tags?`, `series?`, `series_index?`, `publisher?`, `pubdate?`, `languages?`, `comments?`, `identifiers?`, `custom_columns?`, `list_mode?` |
| `cwng_metadata_typeahead` | `GET /api/v1/metadata/typeahead/<field>` | `field`, `q` |
| `cwng_search_external_metadata` | `POST /metadata/search` | `query`, `locale?` |
| `cwng_set_book_cover` | `POST /api/v1/books/<id>/cover` | `book_id`, `url` (or base64 image) |
| `cwng_convert_book` | `POST /api/v1/books/<id>/convert` | `book_id`, `from_format`, `to_format` |
| `cwng_delete_book` | `POST /api/v1/books/<id>/delete` | `book_id` |
| `cwng_delete_book_format` | `POST /api/v1/books/<id>/formats/<fmt>/delete` | `book_id`, `format` |
| `cwng_send_to_ereader` | `POST /api/v1/books/<id>/send` | `book_id`, `format`, `convert?: bool`, `emails?: string` |
| `cwng_list_send_recipients` | `GET /api/v1/send-recipients` | — |
| `cwng_queue_device_delivery` | `POST /api/v1/books/<id>/device-deliveries` | `book_id`, `device_id` |
| `cwng_rename_tag` | `POST /api/v1/tags/<id>` | `tag_id`, `name`, `merge?: bool` |
| `cwng_delete_tag` | `DELETE /api/v1/tags/<id>` | `tag_id` |

### Issue #7 — CWNG: Upload/Download, Tasks, Stats & Remaining Endpoints

| Proposed MCP Tool | Upstream Endpoint(s) | Key Inputs |
| --- | --- | --- |
| `cwng_upload_book` | `POST /api/v1/upload` | `filename`, `content_base64` (or local `file_path` in stdio mode) |
| `cwng_add_book_format` | `POST /api/v1/books/<id>/formats` | `book_id`, `filename`, `content_base64` |
| `cwng_download_book` | `GET /download/<id>/<fmt>` | `book_id`, `format`, `output_path?` |
| `cwng_list_tasks` | `GET /api/v1/tasks` | — |
| `cwng_cancel_task` | `POST /api/v1/tasks/<task_id>/cancel` | `task_id` |
| `cwng_get_library_stats` | `GET /api/v1/about` | — |
| `cwng_list_duplicates` | `GET /api/v1/duplicates` | — |
| `cwng_trigger_duplicate_scan` | `POST /api/v1/duplicates/scan` | — |
| `cwng_list_annotations` | `GET /annotations/<book_id>/data.json` | `book_id` |
| `cwng_export_annotations` | `GET /annotations/<book_id>/export.<fmt>` | `book_id`, `format` (`md`\|`csv`\|`json`) |
| `cwng_list_custom_columns` | `GET /api/v1/columns` | — |
| `cwng_get_current_user` | `GET /api/v1/auth/me` | — |

### Issue #8 — Shelfmark: Search, Download Queue, Status, History & Settings

| Proposed MCP Tool | Upstream Endpoint(s) | Key Inputs |
| --- | --- | --- |
| `shelfmark_health` | `GET /api/health`, `GET /api/config` | — |
| `shelfmark_list_metadata_providers` | `GET /api/metadata/providers` | — |
| `shelfmark_search_books` | `GET /api/metadata/search` | `query`, `provider?`, `content_type?`, `limit?`, `page?`, `sort?` |
| `shelfmark_get_book_metadata` | `GET /api/metadata/book/<provider>/<book_id>` | `provider`, `book_id` |
| `shelfmark_list_release_sources` | `GET /api/release-sources` | — |
| `shelfmark_search_releases` | `GET /api/releases` | `provider`, `book_id`, `source?`, `content_type?`, `languages?`, `manual_query?`, `expand_search?` |
| `shelfmark_inspect_release` | `POST /api/releases/inspect` | `release` (JSON object from `shelfmark_search_releases`) |
| `shelfmark_queue_download` | `POST /api/releases/download` | `source`, `source_id`, `title`, `format?`, `size?`, `content_type?`, `priority?`, `extra?` |
| `shelfmark_get_status` | `GET /api/status` | — |
| `shelfmark_list_active_downloads` | `GET /api/downloads/active` | — |
| `shelfmark_get_queue_order` | `GET /api/queue/order` | — |
| `shelfmark_set_queue_priority` | `PUT /api/queue/<book_id>/priority` | `book_id`, `priority` |
| `shelfmark_cancel_download` | `DELETE /api/download/<book_id>/cancel` | `book_id` |
| `shelfmark_retry_download` | `POST /api/download/<book_id>/retry` | `book_id` |
| `shelfmark_get_activity` | `GET /api/activity/snapshot` | — |
| `shelfmark_get_history` | `GET /api/activity/history` | `limit?`, `offset?`, `status?`, `search?` |
| `shelfmark_clear_history` | `DELETE /api/activity/history` | — |
| `shelfmark_list_requests` | `GET /api/requests`, `GET /api/admin/requests` | `admin?: bool`, `status?`, `limit?`, `offset?` |
| `shelfmark_create_request` | `POST /api/requests` | Request payload |
| `shelfmark_manage_request` | `POST /api/admin/requests/<id>/{fulfil,reject,reopen}` / `DELETE /api/requests/<id>` | `request_id`, `action`, `note?` |
| `shelfmark_get_stats` | `GET /api/stats` | — |
| `shelfmark_get_settings` | `GET /api/settings`, `GET /api/settings/<tab>` | `tab?` |
| `shelfmark_update_settings` | `PUT /api/settings/<tab>` | `tab`, `values` |

---

## 6. Caveats, Gaps & Implementation Notes

1. **CWNG Magic Shelf Mutations are Legacy Routes**:
   - Reading magic shelves and their books is JSON under `/api/v1/magicshelves` and `/api/v1/magicshelf/<id>`, **but** creating, editing, duplicating, and deleting magic shelves still live on legacy routes (`POST /magicshelf`, `POST /magicshelf/<id>/edit`, `POST /magicshelf/<id>/delete`, `POST /magicshelf/<id>/duplicate`), which require session cookie + CSRF token and may return `302` redirects on success.
2. **CWNG Login Rate Limit**:
   - `POST /api/v1/auth/login` enforces `3/minute` and `40/day` per `(IP, username)`. Issue #3 must cache the authenticated cookie jar and serialize re-login attempts behind an async mutex.
3. **CWNG Basic Auth Allow-List**:
   - HTTP Basic Auth (including App Passwords) only works on 16 read and 4 write endpoints under `/api/v1`. Endpoints like metadata editing, shelf CRUD, ratings, reviews, upload, and e-reader sending **require** a session cookie + CSRF token.
4. **CWNG CWA Stats Page is HTML-Only**:
   - `/cwa-stats-show` renders Jinja HTML templates. For structured data, prefer `GET /api/v1/about` (library counts + versions), `GET /api/v1/tasks` (worker queue), `GET /cwa-scheduled/upcoming` (JSON), and `GET /cwa-stats-export-csv/<tab_name>` (CSV).
5. **Binary Payloads over MCP**:
   - Book downloads (`/download/<id>/<fmt>`) and covers (`/cover/<id>`) return raw bytes. For MCP responses, return covers as MCP image content (base64) and support either writing downloads to a path (in `stdio` mode) or returning metadata/download URLs (in `http` mode) to avoid blowing up LLM context windows.
6. **Shelfmark Two-Step Download Flow**:
   - Shelfmark separates **metadata search** (`GET /api/metadata/search` → `{provider, provider_id}`) from **release search** (`GET /api/releases?provider=...&book_id=...` → `{source, source_id, ...}`) and **download queueing** (`POST /api/releases/download` with the release object). Agents should call these in sequence.
7. **Shelfmark `/api/auth/check` vs `/api/status`**:
   - `/api/auth/check` intentionally ignores `SHELFMARK_API_KEY`. Always validate API-key auth against `GET /api/status` or `GET /api/health`.
