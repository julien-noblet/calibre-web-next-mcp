use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::server::CalibreMcpServer;
use crate::tools::{client_error_result, into_tool_result};

/// Query parameters for `cwng_list_books` (`GET /api/v1/books`).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct ListBooksParams {
    /// 1-based page number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Number of books per page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
    /// Sort order: `new`, `old`, `abc`, `zyx`, `authaz`, `authza`, `pubnew`, `pubold`,
    /// `seriesasc`, `seriesdesc`, `ratingdesc`, `ratingasc`, `hotdesc`, or a custom sort key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    /// Free-text search query across catalog fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    /// Filter by author ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<i64>,
    /// Filter by series ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<i64>,
    /// Filter by tag/category ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<i64>,
    /// Filter by hierarchical tag path (e.g. `Fiction.Sci-Fi`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_path: Option<String>,
    /// Filter by publisher ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<i64>,
    /// Filter by language code (e.g. `eng`, `fra`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Filter by household/catalog rating ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<i64>,
    /// Filter by personal rating value (`0`–`10`, half-stars x 2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub personal_rating: Option<i64>,
    /// Filter by ebook file format (e.g. `EPUB`, `PDF`, `AZW3`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Named catalog view/filter: `read`, `unread`, `in_progress`, `did_not_finish`,
    /// `on_hold`, `favorites`, `rated`, `archived`, `discover` (random/discover), or `hot`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    /// Whether to include hidden books in the results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_hidden: Option<bool>,
    /// When true, returns matching IDs across all pages (used by bulk views).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_all: Option<bool>,
}

/// Multi-criteria filter payload for `cwng_advanced_search` (`POST /api/v1/search/advanced`).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct AdvancedSearchParams {
    /// Book title substring.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Author name substring.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Publisher name substring.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Series name substring.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    /// Tag IDs or names that must be present on matching books.
    #[serde(alias = "include_tags", skip_serializing_if = "Option::is_none")]
    pub include_tag: Option<Vec<String>>,
    /// Tag IDs or names that must be excluded from matching books.
    #[serde(alias = "exclude_tags", skip_serializing_if = "Option::is_none")]
    pub exclude_tag: Option<Vec<String>>,
    /// Language codes to include (e.g. `["eng", "fra"]`).
    #[serde(alias = "include_languages", skip_serializing_if = "Option::is_none")]
    pub include_language: Option<Vec<String>>,
    /// Language codes to exclude.
    #[serde(alias = "exclude_languages", skip_serializing_if = "Option::is_none")]
    pub exclude_language: Option<Vec<String>>,
    /// Minimum rating (`0`–`5` stars or `0`–`10` depending on CWNG schema).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating_low: Option<i64>,
    /// Maximum rating.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating_high: Option<i64>,
    /// Publication date lower bound (`YYYY-MM-DD`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publishstart: Option<String>,
    /// Publication date upper bound (`YYYY-MM-DD`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publishend: Option<String>,
    /// Filter by reading status (e.g. `unread`, `in_progress`, `finished`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_status: Option<String>,
    /// Substring match on book description / comments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<String>,
    /// 1-based page number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Number of books per page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
    /// Sort key (same values as `cwng_list_books`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    /// Optional custom column filters merged directly into the search payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_columns: Option<Map<String, Value>>,
}

/// Parameters for `cwng_get_book` (`GET /api/v1/books/<id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BookIdParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
}

/// Supported CWNG cover image resolutions.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CoverResolution {
    /// Small thumbnail.
    Sm,
    /// Medium resolution.
    Md,
    /// Large resolution.
    Lg,
    /// Original full-size cover image.
    Og,
}

impl CoverResolution {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Md => "md",
            Self::Lg => "lg",
            Self::Og => "og",
        }
    }
}

/// Parameters for `cwng_get_book_cover` (`GET /cover/<id>[/<resolution>]`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetBookCoverParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Optional resolution preset: `sm`, `md`, `lg`, or `og`.
    pub resolution: Option<CoverResolution>,
}

/// Shared pagination/filter parameters for taxonomy list endpoints (`authors`, `series`, `publishers`).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct TaxonomyListParams {
    /// Optional case-insensitive name filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    /// Maximum number of items to return (`1`–`500`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Zero-based pagination offset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
    /// Only include entries with at least this many books.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_count: Option<u32>,
}

/// Parameters for `cwng_list_tags` (`GET /api/v1/tags` or `GET /api/v1/tags/tree`).
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ListTagsParams {
    /// If true, returns the hierarchical tag/category tree (`/api/v1/tags/tree`) instead of a flat list.
    pub hierarchical: Option<bool>,
}

/// Parameters for `cwng_list_ratings` (`GET /api/v1/ratings` or `GET /api/v1/personal-ratings`).
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ListRatingsParams {
    /// If true, lists personal rating buckets (`/api/v1/personal-ratings`, `0`–`10`) instead of household/catalog ratings.
    pub personal: Option<bool>,
}

/// Parameters for `cwng_list_global_library` (`GET /api/v1/library/global`).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct GlobalLibraryParams {
    /// 1-based page number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Number of books per page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
    /// Sort order (same values as `cwng_list_books`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    /// Free-text search query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    /// Membership filter: `all` or `not_in_my_library`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
}

#[tool_router(router = cwng_catalog_router, vis = "pub(crate)")]
impl CalibreMcpServer {
    /// Lists and searches books in the Calibre-Web-NextGen catalog with pagination, sorting, and filtering.
    #[tool(
        name = "cwng_list_books",
        description = "List, search, and browse books in Calibre-Web-NextGen with pagination, sorting (including recent via sort=new), and filtering by author, series, tag, publisher, language, rating, format, or named views (discover/random, hot, unread, in_progress, favorites, archived)"
    )]
    pub async fn cwng_list_books(
        &self,
        Parameters(params): Parameters<ListBooksParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json_query("/api/v1/books", &params).await)
    }

    /// Runs a multi-criteria advanced search against Calibre-Web-NextGen.
    #[tool(
        name = "cwng_advanced_search",
        description = "Run a multi-criteria advanced book search in Calibre-Web-NextGen (title, author, series, publisher, include/exclude tags & languages, rating range, publication dates, reading status, comments, custom columns)"
    )]
    pub async fn cwng_advanced_search(
        &self,
        Parameters(mut params): Parameters<AdvancedSearchParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        let custom_columns = params.custom_columns.take();
        let mut payload = match serde_json::to_value(&params) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        if let Some(extra) = custom_columns {
            for (k, v) in extra {
                payload.insert(k, v);
            }
        }

        into_tool_result(
            client
                .post_json("/api/v1/search/advanced", &Value::Object(payload))
                .await,
        )
    }

    /// Retrieves available filter options (tags, languages, formats, custom columns) for advanced search.
    #[tool(
        name = "cwng_get_search_options",
        description = "Get available filter options (tags, languages, formats, custom columns) for Calibre-Web-NextGen advanced search"
    )]
    pub async fn cwng_get_search_options(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/search/options").await)
    }

    /// Retrieves full details and metadata for a single book.
    #[tool(
        name = "cwng_get_book",
        description = "Get complete details and metadata for a single Calibre-Web-NextGen book by ID (authors, series, tags, formats, identifiers, comments, ratings, reading status, archived/favorite/hidden flags, custom columns)"
    )]
    pub async fn cwng_get_book(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json(&format!("/api/v1/books/{book_id}")).await)
    }

    /// Retrieves a book's cover image as MCP image content (base64).
    #[tool(
        name = "cwng_get_book_cover",
        description = "Fetch a Calibre-Web-NextGen book's cover image as MCP image content (base64), with optional resolution preset (sm, md, lg, og)"
    )]
    pub async fn cwng_get_book_cover(
        &self,
        Parameters(GetBookCoverParams {
            book_id,
            resolution,
        }): Parameters<GetBookCoverParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        let path = match resolution {
            Some(res) => format!("/cover/{book_id}/{}", res.as_str()),
            None => format!("/cover/{book_id}"),
        };

        match client.download_bytes(&path).await {
            Ok(file) => {
                let encoded = BASE64_STANDARD.encode(&file.bytes);
                let mime_type = file
                    .content_type
                    .as_deref()
                    .and_then(|ct| ct.split(';').next())
                    .map(str::trim)
                    .filter(|ct| !ct.is_empty())
                    .unwrap_or("image/jpeg")
                    .to_owned();
                CallToolResult::success(vec![ContentBlock::image(encoded, mime_type)])
            }
            Err(err) => client_error_result(err),
        }
    }

    /// Lists authors in the library with book counts.
    #[tool(
        name = "cwng_list_authors",
        description = "Browse authors in Calibre-Web-NextGen with book counts, optional search filter, pagination, and minimum book count"
    )]
    pub async fn cwng_list_authors(
        &self,
        Parameters(params): Parameters<TaxonomyListParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json_query("/api/v1/authors", &params).await)
    }

    /// Lists series in the library with book counts.
    #[tool(
        name = "cwng_list_series",
        description = "Browse book series in Calibre-Web-NextGen with book counts, optional search filter, pagination, and minimum book count"
    )]
    pub async fn cwng_list_series(
        &self,
        Parameters(params): Parameters<TaxonomyListParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json_query("/api/v1/series", &params).await)
    }

    /// Lists tags / categories in the library (flat or hierarchical tree).
    #[tool(
        name = "cwng_list_tags",
        description = "Browse tags (categories) in Calibre-Web-NextGen with book counts; set hierarchical=true for the nested tag tree"
    )]
    pub async fn cwng_list_tags(
        &self,
        Parameters(ListTagsParams { hierarchical }): Parameters<ListTagsParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = if hierarchical.unwrap_or(false) {
            "/api/v1/tags/tree"
        } else {
            "/api/v1/tags"
        };
        into_tool_result(client.get_json(path).await)
    }

    /// Lists publishers in the library with book counts.
    #[tool(
        name = "cwng_list_publishers",
        description = "Browse publishers in Calibre-Web-NextGen with book counts, optional search filter, pagination, and minimum book count"
    )]
    pub async fn cwng_list_publishers(
        &self,
        Parameters(params): Parameters<TaxonomyListParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json_query("/api/v1/publishers", &params).await)
    }

    /// Lists languages present in the library with book counts.
    #[tool(
        name = "cwng_list_languages",
        description = "List all languages in Calibre-Web-NextGen with book counts"
    )]
    pub async fn cwng_list_languages(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/languages").await)
    }

    /// Lists ebook file formats present in the library with book counts.
    #[tool(
        name = "cwng_list_formats",
        description = "List all ebook file formats (e.g. EPUB, PDF, AZW3) in Calibre-Web-NextGen with book counts"
    )]
    pub async fn cwng_list_formats(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/formats").await)
    }

    /// Lists household or personal rating buckets with book counts.
    #[tool(
        name = "cwng_list_ratings",
        description = "List rating buckets with book counts in Calibre-Web-NextGen (set personal=true for personal ratings instead of household/catalog ratings)"
    )]
    pub async fn cwng_list_ratings(
        &self,
        Parameters(ListRatingsParams { personal }): Parameters<ListRatingsParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = if personal.unwrap_or(false) {
            "/api/v1/personal-ratings"
        } else {
            "/api/v1/ratings"
        };
        into_tool_result(client.get_json(path).await)
    }

    /// Lists books in the global library (with personal-library membership flags).
    #[tool(
        name = "cwng_list_global_library",
        description = "Browse the global Calibre-Web-NextGen library (requires role_browse_global), with pagination, sorting, search, and all/not_in_my_library filter"
    )]
    pub async fn cwng_list_global_library(
        &self,
        Parameters(params): Parameters<GlobalLibraryParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json_query("/api/v1/library/global", &params)
                .await,
        )
    }
}
