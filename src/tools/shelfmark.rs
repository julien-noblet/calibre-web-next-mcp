use std::collections::BTreeMap;
use std::fmt::Write as _;

use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars::{self, JsonSchema},
    tool, tool_router,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clients::ClientError;
use crate::server::CalibreMcpServer;

// ---------------------------------------------------------------------------
// Parameter schemas
// ---------------------------------------------------------------------------

/// Parameters for `shelfmark_get_metadata_field_options`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MetadataFieldOptionsParams {
    /// Metadata provider identifier (e.g. `hardcover`, `openlibrary`, `googlebooks`).
    pub provider: String,
    /// Dynamic search field name exposed by the provider.
    pub field: String,
}

/// Parameters for `shelfmark_search_books` (`GET /api/metadata/search`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchBooksParams {
    /// Search query (title, author, ISBN, or keywords).
    pub query: String,
    /// Optional metadata provider override (omit to use Shelfmark's active default).
    pub provider: Option<String>,
    /// Content type to search: `ebook` (default) or `audiobook`.
    pub content_type: Option<String>,
    /// Maximum number of results to return (default 40, max 100).
    pub limit: Option<u32>,
    /// 1-based page number (default 1).
    pub page: Option<u32>,
    /// Sort order (`relevance`, `popularity`, `rating`, `newest`, `oldest`).
    pub sort: Option<String>,
    /// Optional provider-specific dynamic search fields forwarded as query parameters.
    pub extra_fields: Option<BTreeMap<String, String>>,
}

/// Parameters for `shelfmark_get_book_metadata` (`GET /api/metadata/book/<provider>/<book_id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetBookMetadataParams {
    /// Metadata provider identifier (e.g. `hardcover`, `openlibrary`).
    pub provider: String,
    /// Book identifier returned by `shelfmark_search_books` (`provider_id`).
    pub book_id: String,
}

/// Parameters for `shelfmark_get_release_record` (`GET /api/release-sources/<source_name>/records/<record_id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetReleaseRecordParams {
    /// Release source name (e.g. `direct_download`, `prowlarr`, `jackett`).
    pub source_name: String,
    /// Record identifier within the release source.
    pub record_id: String,
}

/// Parameters for `shelfmark_search_releases` (`GET /api/releases`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchReleasesParams {
    /// Metadata provider name from `shelfmark_search_books` (required unless `manual_query` is used).
    pub provider: Option<String>,
    /// Book `provider_id` from `shelfmark_search_books` (required unless `manual_query` is used).
    pub book_id: Option<String>,
    /// Restrict search to a single release source (omit to search all enabled sources).
    pub source: Option<String>,
    /// Content type: `ebook` or `audiobook`.
    pub content_type: Option<String>,
    /// Optional list of ISO language codes to filter releases (e.g. `["en", "fr"]`).
    pub languages: Option<Vec<String>>,
    /// Manual search query override (can be used instead of `provider` + `book_id`).
    pub manual_query: Option<String>,
    /// Optional list of indexer names/IDs to query.
    pub indexers: Option<Vec<String>>,
    /// Expand search beyond default provider/source filters.
    pub expand_search: Option<bool>,
}

/// Parameters for `shelfmark_inspect_release` (`POST /api/releases/inspect`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct InspectReleaseParams {
    /// Release JSON object returned by `shelfmark_search_releases`.
    pub release: Value,
}

/// Parameters for `shelfmark_queue_download` (`POST /api/releases/download`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct QueueDownloadParams {
    /// Release source identifier (e.g. `direct_download`, `prowlarr`).
    pub source: String,
    /// Release source-specific item ID.
    pub source_id: String,
    /// Book/release title.
    pub title: String,
    /// File format (e.g. `epub`, `pdf`, `m4b`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Human-readable file size from the release listing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// Content type (`ebook` or `audiobook`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Optional download queue priority.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    /// Additional release metadata (`extra` field returned by `shelfmark_search_releases`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
    /// Optional Shelfmark request ID to associate with this download.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<i64>,
    /// Optional target user ID when queuing a download on behalf of another user (admin).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_behalf_of_user_id: Option<i64>,
}

/// Parameters for `shelfmark_set_queue_priority` (`PUT /api/queue/<book_id>/priority`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetQueuePriorityParams {
    /// Queued download/book identifier.
    pub book_id: String,
    /// New integer queue priority.
    pub priority: i32,
}

/// Parameters for `shelfmark_reorder_queue` (`POST /api/queue/reorder`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReorderQueueParams {
    /// Ordered list of queued book IDs from highest to lowest priority.
    pub order: Vec<String>,
}

/// Parameters for `shelfmark_cancel_download` and `shelfmark_retry_download`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BookDownloadIdParams {
    /// Download/book identifier from `shelfmark_get_status` or `shelfmark_list_active_downloads`.
    pub book_id: String,
}

/// Parameters for `shelfmark_local_download` (`GET /api/localdownload?id=...`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LocalDownloadParams {
    /// Completed download identifier.
    pub id: String,
    /// Optional local filesystem path to save the downloaded file (useful in `stdio` mode).
    /// If omitted, returns file metadata without dumping raw binary content.
    pub output_path: Option<String>,
}

/// Parameters for `shelfmark_get_history` (`GET /api/activity/history`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetHistoryParams {
    /// Maximum number of history entries to return.
    pub limit: Option<u32>,
    /// Pagination offset.
    pub offset: Option<u32>,
    /// Optional status filter (e.g. `complete`, `error`, `cancelled`).
    pub status: Option<String>,
    /// Optional search query across history records.
    pub search: Option<String>,
}

/// Parameters for `shelfmark_dismiss_activity`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DismissActivityParams {
    /// Activity item type for single dismissal (used with `item_key`).
    pub item_type: Option<String>,
    /// Activity item key for single dismissal (used with `item_type`).
    pub item_key: Option<String>,
    /// Optional list of `{item_type, item_key}` objects for bulk dismissal.
    pub items: Option<Vec<Value>>,
}

/// Parameters for `shelfmark_list_requests`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListRequestsParams {
    /// If `true`, list all users' requests via `GET /api/admin/requests` (requires admin).
    /// Defaults to `false` (`GET /api/requests`).
    pub admin: Option<bool>,
    /// Optional status filter (e.g. `pending`, `fulfilled`, `rejected`).
    pub status: Option<String>,
    /// Maximum number of requests to return.
    pub limit: Option<u32>,
    /// Pagination offset.
    pub offset: Option<u32>,
}

/// Parameters for `shelfmark_create_request` (`POST /api/requests`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateRequestParams {
    /// Book or release request JSON payload expected by Shelfmark.
    pub request: Value,
}

/// Supported actions for `shelfmark_manage_request`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestAction {
    /// Approve and queue download for the request (`POST /api/admin/requests/<id>/fulfil`).
    Fulfil,
    /// Reject the request (`POST /api/admin/requests/<id>/reject`).
    Reject,
    /// Reopen a rejected/failed request (`POST /api/admin/requests/<id>/reopen`).
    Reopen,
    /// Cancel own pending request (`DELETE /api/requests/<id>`).
    Cancel,
}

/// Parameters for `shelfmark_manage_request`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ManageRequestParams {
    /// Numeric Shelfmark request ID.
    pub request_id: u64,
    /// Action to perform: `fulfil`, `reject`, `reopen`, or `cancel`.
    pub action: RequestAction,
    /// Optional rejection note (used when `action` is `reject`).
    pub note: Option<String>,
    /// Optional release payload (used when `action` is `fulfil`).
    pub release: Option<Value>,
}

/// Parameters for `shelfmark_get_settings`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetSettingsParams {
    /// Optional settings tab name (omit to fetch all settings tabs and schemas).
    pub tab: Option<String>,
}

/// Parameters for `shelfmark_update_settings` (`PUT /api/settings/<tab>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateSettingsParams {
    /// Settings tab name to update.
    pub tab: String,
    /// Key/value settings updates for the tab.
    pub values: BTreeMap<String, Value>,
}

// ---------------------------------------------------------------------------
// Shelfmark MCP tools
// ---------------------------------------------------------------------------

#[tool_router(router = shelfmark_tool_router, vis = "pub(crate)")]
impl CalibreMcpServer {
    /// Check Shelfmark health and runtime configuration (`GET /api/health` and `GET /api/config`).
    #[tool(
        name = "shelfmark_health",
        description = "Check Shelfmark health and retrieve runtime configuration (enabled providers, sources, auth mode, content types, features)"
    )]
    pub async fn shelfmark_health(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        let (health_res, config_res) = tokio::join!(
            client.get_json::<Value>("/api/health"),
            client.get_json::<Value>("/api/config"),
        );

        let health = match health_res {
            Ok(v) => v,
            Err(err) => return client_error_result(err),
        };

        let mut payload = json!({
            "healthy": true,
            "base_url": client.base_url(),
            "auth_mode": client.auth_mode_label(),
            "health": health,
        });

        match config_res {
            Ok(config) => {
                payload["config"] = config;
            }
            Err(err) => {
                payload["config_error"] = Value::String(err.to_string());
            }
        }

        ok_json_result(&payload)
    }

    /// Retrieve Shelfmark statistics (`GET /api/stats`).
    #[tool(
        name = "shelfmark_get_stats",
        description = "Get Shelfmark statistics: books added (7d/30d by format), queue counts, request outcomes, and recent failures"
    )]
    pub async fn shelfmark_get_stats(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/stats").await)
    }

    /// List configured and available Shelfmark metadata providers (`GET /api/metadata/providers`).
    #[tool(
        name = "shelfmark_list_metadata_providers",
        description = "List configured and available Shelfmark metadata providers (Hardcover, OpenLibrary, Google Books, etc.)"
    )]
    pub async fn shelfmark_list_metadata_providers(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/metadata/providers").await)
    }

    /// Get active metadata provider configuration and search fields (`GET /api/metadata/config`).
    #[tool(
        name = "shelfmark_get_metadata_config",
        description = "Get Shelfmark's active metadata provider configuration and available dynamic search fields"
    )]
    pub async fn shelfmark_get_metadata_config(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/metadata/config").await)
    }

    /// Get dynamic options for a metadata provider search field (`GET /api/metadata/field-options`).
    #[tool(
        name = "shelfmark_get_metadata_field_options",
        description = "Get dynamic dropdown/filter options for a Shelfmark metadata provider search field"
    )]
    pub async fn shelfmark_get_metadata_field_options(
        &self,
        Parameters(params): Parameters<MetadataFieldOptionsParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if params.provider.trim().is_empty() || params.field.trim().is_empty() {
            return error_result("both `provider` and `field` must be non-empty");
        }
        let query = [
            ("provider", params.provider.trim()),
            ("field", params.field.trim()),
        ];
        json_result(
            client
                .get_json_query::<Value, _>("/api/metadata/field-options", &query)
                .await,
        )
    }

    /// Search external book metadata (Step 1 of Shelfmark's two-step download flow).
    #[tool(
        name = "shelfmark_search_books",
        description = "Step 1 of Shelfmark download flow: search external metadata providers for books or audiobooks. Returns provider and provider_id values to pass to shelfmark_search_releases."
    )]
    pub async fn shelfmark_search_books(
        &self,
        Parameters(params): Parameters<SearchBooksParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let query_str = params.query.trim();
        if query_str.is_empty() {
            return error_result("`query` must be non-empty");
        }

        let mut query: Vec<(String, String)> = vec![("query".to_owned(), query_str.to_owned())];
        if let Some(provider) = non_empty_trimmed(params.provider.as_deref()) {
            query.push(("provider".to_owned(), provider.to_owned()));
        }
        if let Some(content_type) = non_empty_trimmed(params.content_type.as_deref()) {
            query.push(("content_type".to_owned(), content_type.to_owned()));
        }
        if let Some(limit) = params.limit {
            query.push(("limit".to_owned(), limit.clamp(1, 100).to_string()));
        }
        if let Some(page) = params.page {
            query.push(("page".to_owned(), page.max(1).to_string()));
        }
        if let Some(sort) = non_empty_trimmed(params.sort.as_deref()) {
            query.push(("sort".to_owned(), sort.to_owned()));
        }
        if let Some(extra) = params.extra_fields {
            for (k, v) in extra {
                if !k.trim().is_empty() && !v.trim().is_empty() {
                    query.push((k, v));
                }
            }
        }

        json_result(
            client
                .get_json_query::<Value, _>("/api/metadata/search", &query)
                .await,
        )
    }

    /// Fetch full book metadata from a specific provider (`GET /api/metadata/book/<provider>/<book_id>`).
    #[tool(
        name = "shelfmark_get_book_metadata",
        description = "Fetch full book metadata from a specific Shelfmark metadata provider using provider and provider_id"
    )]
    pub async fn shelfmark_get_book_metadata(
        &self,
        Parameters(params): Parameters<GetBookMetadataParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let provider = match encode_path_segment("provider", &params.provider) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        let book_id = match encode_path_segment("book_id", &params.book_id) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        let path = format!("/api/metadata/book/{provider}/{book_id}");
        json_result(client.get_json::<Value>(&path).await)
    }

    /// List available/enabled release sources (`GET /api/release-sources`).
    #[tool(
        name = "shelfmark_list_release_sources",
        description = "List available and enabled Shelfmark release sources (direct_download, prowlarr, jackett, newznab, irc, slskd, etc.)"
    )]
    pub async fn shelfmark_list_release_sources(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/release-sources").await)
    }

    /// Fetch raw record details from a release source (`GET /api/release-sources/<source_name>/records/<record_id>`).
    #[tool(
        name = "shelfmark_get_release_record",
        description = "Fetch raw record details from a specific Shelfmark release source"
    )]
    pub async fn shelfmark_get_release_record(
        &self,
        Parameters(params): Parameters<GetReleaseRecordParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let source_name = match encode_path_segment("source_name", &params.source_name) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        let record_id = match encode_multi_segment_path("record_id", &params.record_id) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        let path = format!("/api/release-sources/{source_name}/records/{record_id}");
        json_result(client.get_json::<Value>(&path).await)
    }

    /// Search downloadable releases across configured sources (Step 2 of Shelfmark's two-step flow).
    #[tool(
        name = "shelfmark_search_releases",
        description = "Step 2 of Shelfmark download flow: search downloadable releases for a book (using provider + book_id from shelfmark_search_books, or manual_query). Pass a chosen release to shelfmark_queue_download."
    )]
    pub async fn shelfmark_search_releases(
        &self,
        Parameters(params): Parameters<SearchReleasesParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        let provider = non_empty_trimmed(params.provider.as_deref());
        let book_id = non_empty_trimmed(params.book_id.as_deref());
        let manual_query = non_empty_trimmed(params.manual_query.as_deref());

        if manual_query.is_none() && (provider.is_none() || book_id.is_none()) {
            return error_result(
                "provide both `provider` and `book_id` (from shelfmark_search_books), or provide `manual_query`",
            );
        }

        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(p) = provider {
            query.push(("provider".to_owned(), p.to_owned()));
        }
        if let Some(id) = book_id {
            query.push(("book_id".to_owned(), id.to_owned()));
        }
        if let Some(source) = non_empty_trimmed(params.source.as_deref()) {
            query.push(("source".to_owned(), source.to_owned()));
        }
        if let Some(content_type) = non_empty_trimmed(params.content_type.as_deref()) {
            query.push(("content_type".to_owned(), content_type.to_owned()));
        }
        if let Some(languages) = params.languages {
            let joined = languages
                .into_iter()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(",");
            if !joined.is_empty() {
                query.push(("languages".to_owned(), joined));
            }
        }
        if let Some(mq) = manual_query {
            query.push(("manual_query".to_owned(), mq.to_owned()));
        }
        if let Some(indexers) = params.indexers {
            let joined = indexers
                .into_iter()
                .map(|i| i.trim().to_owned())
                .filter(|i| !i.is_empty())
                .collect::<Vec<_>>()
                .join(",");
            if !joined.is_empty() {
                query.push(("indexers".to_owned(), joined));
            }
        }
        if let Some(expand) = params.expand_search {
            query.push(("expand_search".to_owned(), expand.to_string()));
        }

        json_result(
            client
                .get_json_query::<Value, _>("/api/releases", &query)
                .await,
        )
    }

    /// Inspect a release in detail before queuing a download (`POST /api/releases/inspect`).
    #[tool(
        name = "shelfmark_inspect_release",
        description = "Inspect detailed metadata/files of a Shelfmark release payload before queuing a download"
    )]
    pub async fn shelfmark_inspect_release(
        &self,
        Parameters(params): Parameters<InspectReleaseParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if !params.release.is_object() {
            return error_result(
                "`release` must be a JSON object returned by shelfmark_search_releases",
            );
        }
        json_result(
            client
                .post_json::<Value, Value>("/api/releases/inspect", &params.release)
                .await,
        )
    }

    /// Queue a release for download (`POST /api/releases/download`).
    #[tool(
        name = "shelfmark_queue_download",
        description = "Queue a book/audiobook release for download in Shelfmark using source, source_id, and title from shelfmark_search_releases"
    )]
    pub async fn shelfmark_queue_download(
        &self,
        Parameters(params): Parameters<QueueDownloadParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if params.source.trim().is_empty()
            || params.source_id.trim().is_empty()
            || params.title.trim().is_empty()
        {
            return error_result("`source`, `source_id`, and `title` must all be non-empty");
        }
        json_result(
            client
                .post_json::<QueueDownloadParams, Value>("/api/releases/download", &params)
                .await,
        )
    }

    /// Get the full download status snapshot (`GET /api/status`).
    #[tool(
        name = "shelfmark_get_status",
        description = "Get Shelfmark's full download status snapshot across all buckets: queued, downloading, complete, error, cancelled, locating, and resolving"
    )]
    pub async fn shelfmark_get_status(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/status").await)
    }

    /// List active downloads with live progress (`GET /api/downloads/active`).
    #[tool(
        name = "shelfmark_list_active_downloads",
        description = "List currently active Shelfmark downloads with progress details"
    )]
    pub async fn shelfmark_list_active_downloads(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/downloads/active").await)
    }

    /// Get the ordered download queue (`GET /api/queue/order`).
    #[tool(
        name = "shelfmark_get_queue_order",
        description = "Get the ordered list of queued Shelfmark book IDs and their priorities"
    )]
    pub async fn shelfmark_get_queue_order(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/queue/order").await)
    }

    /// Update the priority of a queued download (`PUT /api/queue/<book_id>/priority`).
    #[tool(
        name = "shelfmark_set_queue_priority",
        description = "Set the integer queue priority of a queued Shelfmark download"
    )]
    pub async fn shelfmark_set_queue_priority(
        &self,
        Parameters(params): Parameters<SetQueuePriorityParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let book_id = match encode_multi_segment_path("book_id", &params.book_id) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        let path = format!("/api/queue/{book_id}/priority");
        let body = json!({ "priority": params.priority });
        json_result(client.put_json::<Value, Value>(&path, &body).await)
    }

    /// Reorder the download queue (`POST /api/queue/reorder`).
    #[tool(
        name = "shelfmark_reorder_queue",
        description = "Reorder Shelfmark's download queue by providing the desired ordered list of queued book IDs"
    )]
    pub async fn shelfmark_reorder_queue(
        &self,
        Parameters(params): Parameters<ReorderQueueParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if params.order.is_empty() {
            return error_result("`order` must contain at least one book_id");
        }
        let body = json!({ "order": params.order });
        json_result(
            client
                .post_json::<Value, Value>("/api/queue/reorder", &body)
                .await,
        )
    }

    /// Cancel an active or queued download (`DELETE /api/download/<book_id>/cancel`).
    #[tool(
        name = "shelfmark_cancel_download",
        description = "Cancel an active or queued download in Shelfmark"
    )]
    pub async fn shelfmark_cancel_download(
        &self,
        Parameters(params): Parameters<BookDownloadIdParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let book_id = match encode_multi_segment_path("book_id", &params.book_id) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        let path = format!("/api/download/{book_id}/cancel");
        json_result(client.delete_json::<Value>(&path).await)
    }

    /// Retry a failed or cancelled download (`POST /api/download/<book_id>/retry`).
    #[tool(
        name = "shelfmark_retry_download",
        description = "Retry a failed or cancelled download in Shelfmark"
    )]
    pub async fn shelfmark_retry_download(
        &self,
        Parameters(params): Parameters<BookDownloadIdParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let book_id = match encode_multi_segment_path("book_id", &params.book_id) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        let path = format!("/api/download/{book_id}/retry");
        json_result(client.post_empty::<Value>(&path).await)
    }

    /// Download a completed file locally (`GET /api/localdownload?id=...`).
    #[tool(
        name = "shelfmark_local_download",
        description = "Fetch a completed file from Shelfmark's local download endpoint (when browser-download mode is enabled). Optionally saves it to `output_path` and returns file metadata."
    )]
    pub async fn shelfmark_local_download(
        &self,
        Parameters(params): Parameters<LocalDownloadParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let id = params.id.trim();
        if id.is_empty() {
            return error_result("`id` must be non-empty");
        }

        let encoded_id = encode_query_component(id);
        let path = format!("/api/localdownload?id={encoded_id}");
        let file = match client.download_bytes(&path).await {
            Ok(f) => f,
            Err(err) => return client_error_result(err),
        };

        let size_bytes = file.bytes.len();
        let saved_to = if let Some(out) = non_empty_trimmed(params.output_path.as_deref()) {
            let out_owned = out.to_owned();
            let bytes = file.bytes.clone();
            match tokio::task::spawn_blocking(move || std::fs::write(&out_owned, &bytes)).await {
                Ok(Ok(())) => Some(out.to_owned()),
                Ok(Err(err)) => {
                    return error_result(format!("failed to write file to `{out}`: {err}"));
                }
                Err(err) => {
                    return error_result(format!("failed to save file to `{out}`: {err}"));
                }
            }
        } else {
            None
        };

        let mut payload = json!({
            "id": id,
            "filename": file.filename,
            "content_type": file.content_type,
            "size_bytes": size_bytes,
        });
        if let Some(saved) = saved_to {
            payload["saved_to"] = Value::String(saved);
        }
        ok_json_result(&payload)
    }

    /// Get the combined activity snapshot (`GET /api/activity/snapshot`).
    #[tool(
        name = "shelfmark_get_activity",
        description = "Get Shelfmark's combined activity snapshot: active downloads, recent completions, requests, and dismissals"
    )]
    pub async fn shelfmark_get_activity(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/activity/snapshot").await)
    }

    /// Get paginated download history (`GET /api/activity/history`).
    #[tool(
        name = "shelfmark_get_history",
        description = "Get paginated Shelfmark download history with optional status and search filters"
    )]
    pub async fn shelfmark_get_history(
        &self,
        Parameters(params): Parameters<GetHistoryParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(limit) = params.limit {
            query.push(("limit".to_owned(), limit.to_string()));
        }
        if let Some(offset) = params.offset {
            query.push(("offset".to_owned(), offset.to_string()));
        }
        if let Some(status) = non_empty_trimmed(params.status.as_deref()) {
            query.push(("status".to_owned(), status.to_owned()));
        }
        if let Some(search) = non_empty_trimmed(params.search.as_deref()) {
            query.push(("search".to_owned(), search.to_owned()));
        }
        json_result(
            client
                .get_json_query::<Value, _>("/api/activity/history", &query)
                .await,
        )
    }

    /// Clear Shelfmark download history (`DELETE /api/activity/history`).
    #[tool(
        name = "shelfmark_clear_history",
        description = "Clear all Shelfmark download history records"
    )]
    pub async fn shelfmark_clear_history(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.delete_json::<Value>("/api/activity/history").await)
    }

    /// Dismiss one or more Shelfmark activity items (`POST /api/activity/dismiss` or `dismiss-many`).
    #[tool(
        name = "shelfmark_dismiss_activity",
        description = "Dismiss a single Shelfmark activity item (item_type + item_key) or multiple items in bulk (items)"
    )]
    pub async fn shelfmark_dismiss_activity(
        &self,
        Parameters(params): Parameters<DismissActivityParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        if let Some(items) = params.items
            && !items.is_empty()
        {
            let body = json!({ "items": items });
            return json_result(
                client
                    .post_json::<Value, Value>("/api/activity/dismiss-many", &body)
                    .await,
            );
        }

        match (
            non_empty_trimmed(params.item_type.as_deref()),
            non_empty_trimmed(params.item_key.as_deref()),
        ) {
            (Some(item_type), Some(item_key)) => {
                let body = json!({ "item_type": item_type, "item_key": item_key });
                json_result(
                    client
                        .post_json::<Value, Value>("/api/activity/dismiss", &body)
                        .await,
                )
            }
            _ => error_result(
                "provide either `item_type` and `item_key` for single dismissal, or a non-empty `items` array for bulk dismissal",
            ),
        }
    }

    /// Get the effective download vs request policy for the current user (`GET /api/request-policy`).
    #[tool(
        name = "shelfmark_get_request_policy",
        description = "Get the effective download vs request approval policy for the authenticated Shelfmark user"
    )]
    pub async fn shelfmark_get_request_policy(&self) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        json_result(client.get_json::<Value>("/api/request-policy").await)
    }

    /// List Shelfmark book requests (`GET /api/requests` or `GET /api/admin/requests`).
    #[tool(
        name = "shelfmark_list_requests",
        description = "List Shelfmark book requests for the current user (or all users when admin=true)"
    )]
    pub async fn shelfmark_list_requests(
        &self,
        Parameters(params): Parameters<ListRequestsParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = if params.admin.unwrap_or(false) {
            "/api/admin/requests"
        } else {
            "/api/requests"
        };
        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(status) = non_empty_trimmed(params.status.as_deref()) {
            query.push(("status".to_owned(), status.to_owned()));
        }
        if let Some(limit) = params.limit {
            query.push(("limit".to_owned(), limit.to_string()));
        }
        if let Some(offset) = params.offset {
            query.push(("offset".to_owned(), offset.to_string()));
        }
        json_result(client.get_json_query::<Value, _>(path, &query).await)
    }

    /// Create a new book/release request (`POST /api/requests`).
    #[tool(
        name = "shelfmark_create_request",
        description = "Create a new Shelfmark book or release request"
    )]
    pub async fn shelfmark_create_request(
        &self,
        Parameters(params): Parameters<CreateRequestParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if !params.request.is_object() {
            return error_result("`request` must be a JSON object");
        }
        json_result(
            client
                .post_json::<Value, Value>("/api/requests", &params.request)
                .await,
        )
    }

    /// Manage an existing Shelfmark request: fulfil, reject, reopen (admin), or cancel (owner).
    #[tool(
        name = "shelfmark_manage_request",
        description = "Manage a Shelfmark request by ID: `fulfil` (approve & queue download), `reject` (optional note), `reopen` (admin), or `cancel` (delete own pending request)"
    )]
    pub async fn shelfmark_manage_request(
        &self,
        Parameters(params): Parameters<ManageRequestParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let id = params.request_id;
        match params.action {
            RequestAction::Fulfil => {
                let path = format!("/api/admin/requests/{id}/fulfil");
                match params.release {
                    Some(release) => {
                        json_result(client.post_json::<Value, Value>(&path, &release).await)
                    }
                    None => json_result(client.post_empty::<Value>(&path).await),
                }
            }
            RequestAction::Reject => {
                let path = format!("/api/admin/requests/{id}/reject");
                let body = match non_empty_trimmed(params.note.as_deref()) {
                    Some(note) => json!({ "note": note }),
                    None => json!({}),
                };
                json_result(client.post_json::<Value, Value>(&path, &body).await)
            }
            RequestAction::Reopen => {
                let path = format!("/api/admin/requests/{id}/reopen");
                json_result(client.post_empty::<Value>(&path).await)
            }
            RequestAction::Cancel => {
                let path = format!("/api/requests/{id}");
                json_result(client.delete_json::<Value>(&path).await)
            }
        }
    }

    /// Get Shelfmark settings (`GET /api/settings` or `GET /api/settings/<tab>`).
    #[tool(
        name = "shelfmark_get_settings",
        description = "Get Shelfmark admin settings (all tabs/schemas when `tab` is omitted, or a single settings tab)"
    )]
    pub async fn shelfmark_get_settings(
        &self,
        Parameters(params): Parameters<GetSettingsParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = match non_empty_trimmed(params.tab.as_deref()) {
            Some(tab) => match encode_path_segment("tab", tab) {
                Ok(encoded) => format!("/api/settings/{encoded}"),
                Err(msg) => return error_result(msg),
            },
            None => "/api/settings".to_owned(),
        };
        json_result(client.get_json::<Value>(&path).await)
    }

    /// Update a Shelfmark settings tab (`PUT /api/settings/<tab>`).
    #[tool(
        name = "shelfmark_update_settings",
        description = "Update Shelfmark admin settings for a specific tab"
    )]
    pub async fn shelfmark_update_settings(
        &self,
        Parameters(params): Parameters<UpdateSettingsParams>,
    ) -> CallToolResult {
        let client = match self.shelfmark() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let tab = match encode_path_segment("tab", &params.tab) {
            Ok(v) => v,
            Err(msg) => return error_result(msg),
        };
        if params.values.is_empty() {
            return error_result("`values` must contain at least one setting key/value pair");
        }
        let path = format!("/api/settings/{tab}");
        json_result(
            client
                .put_json::<BTreeMap<String, Value>, Value>(&path, &params.values)
                .await,
        )
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn ok_json_result(value: &Value) -> CallToolResult {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn json_result(res: Result<Value, ClientError>) -> CallToolResult {
    match res {
        Ok(value) => ok_json_result(&value),
        Err(err) => client_error_result(err),
    }
}

fn client_error_result(err: ClientError) -> CallToolResult {
    error_result(err.to_string())
}

fn error_result(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

fn percent_encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn encode_path_segment(label: &str, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("`{label}` must be non-empty"));
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(format!("`{label}` contains invalid path characters"));
    }
    Ok(percent_encode_segment(trimmed))
}

fn encode_multi_segment_path(label: &str, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Err(format!("`{label}` must be non-empty"));
    }
    if trimmed.contains('\\') {
        return Err(format!("`{label}` contains invalid path characters"));
    }
    let mut encoded = Vec::new();
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(format!("`{label}` contains invalid path segment"));
        }
        encoded.push(percent_encode_segment(segment));
    }
    Ok(encoded.join("/"))
}

fn encode_query_component(raw: &str) -> String {
    url::form_urlencoded::byte_serialize(raw.as_bytes()).collect()
}
