use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::server::CalibreMcpServer;
use crate::tools::{
    client_error_result, cwng_catalog::BookIdParams, cwng_organization::ShelfIdParams,
    into_tool_result, json_result, read_local_file, validate_path_segment, validation_error_result,
    write_local_file,
};

/// Maximum binary payload size (2 MiB) allowed for inline base64 book downloads over MCP.
pub const MAX_INLINE_DOWNLOAD_BYTES: usize = 2 * 1024 * 1024;

/// Maximum UTF-8 text export size (512 KiB) returned inline over MCP without `output_path`.
pub const MAX_INLINE_TEXT_EXPORT_BYTES: usize = 512 * 1024;

/// Parameters for `cwng_upload_book` (`POST /api/v1/upload`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UploadBookParams {
    /// Filename including extension (e.g. `dune.epub`). Required when using `content_base64`;
    /// optional when using `file_path` (defaults to the local file's basename).
    pub filename: Option<String>,
    /// Base64-encoded ebook bytes (mutually exclusive with `file_path`).
    pub content_base64: Option<String>,
    /// Local filesystem path to upload (convenient in `stdio` mode; mutually exclusive with `content_base64`).
    pub file_path: Option<String>,
    /// Optional MIME content type (e.g. `application/epub+zip`, `application/pdf`).
    pub content_type: Option<String>,
}

/// Parameters for `cwng_add_book_format` (`POST /api/v1/books/<id>/formats`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddBookFormatParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Filename including extension (e.g. `dune.pdf`). Required when using `content_base64`;
    /// optional when using `file_path`.
    pub filename: Option<String>,
    /// Base64-encoded ebook bytes (mutually exclusive with `file_path`).
    pub content_base64: Option<String>,
    /// Local filesystem path to upload (mutually exclusive with `content_base64`).
    pub file_path: Option<String>,
    /// Optional MIME content type.
    pub content_type: Option<String>,
}

/// Parameters for `cwng_download_book` (`GET /download/<id>/<fmt>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DownloadBookParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Ebook format to download (e.g. `EPUB`, `PDF`, `AZW3`).
    pub format: String,
    /// Optional local file path to save the downloaded book bytes (recommended in `stdio` mode).
    pub output_path: Option<String>,
    /// When true, includes `content_base64` inline in the response if the file is `<= 2 MiB`.
    pub include_base64: Option<bool>,
}

/// Export format for `cwng_export_books` (`POST /api/v1/books/export`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BookExportFormat {
    Csv,
    Json,
}

/// Parameters for `cwng_export_books` (`POST /api/v1/books/export`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportBooksParams {
    /// Export format: `csv` or `json`.
    pub format: BookExportFormat,
    /// Optional list of specific book IDs to export.
    pub book_ids: Option<Vec<i64>>,
    /// Optional catalog filter object forwarded to CWNG's export endpoint.
    pub filter: Option<Value>,
    /// Optional local file path to write the exported payload.
    pub output_path: Option<String>,
}

/// Export format for `cwng_export_annotations` (`GET /annotations/<book_id>/export.<fmt>`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationExportFormat {
    Md,
    Csv,
    Json,
}

impl AnnotationExportFormat {
    fn as_str(self) -> &'static str {
        match self {
            Self::Md => "md",
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// Parameters for `cwng_export_annotations`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportAnnotationsParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Export format: `md`, `csv`, or `json`.
    pub format: AnnotationExportFormat,
}

/// Parameters for `cwng_create_annotation` (`POST /annotations/<book_id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateAnnotationParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// JSON annotation payload accepted by CWNG (e.g. text/highlight, note, chapter, location, color).
    pub annotation: Value,
}

/// Parameters for `cwng_update_annotation` (`PATCH /annotations/<book_id>/<annotation_id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateAnnotationParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Annotation identifier.
    pub annotation_id: String,
    /// JSON patch payload with fields to update.
    pub patch: Value,
}

/// Parameters for `cwng_delete_annotation` (`DELETE /annotations/<book_id>/<annotation_id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteAnnotationParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Annotation identifier.
    pub annotation_id: String,
}

/// Parameters referencing a single custom column ID.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CustomColumnIdParams {
    /// Numeric custom column ID (from `cwng_list_custom_columns`).
    pub col_id: i64,
}

/// Parameters for `cwng_list_custom_column_books` (`GET /api/v1/columns/<col_id>/books`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CustomColumnBooksParams {
    /// Numeric custom column ID.
    pub col_id: i64,
    /// Custom column value to match.
    pub value: String,
    /// 1-based page number.
    pub page: Option<u32>,
    /// Number of books per page.
    pub per_page: Option<u32>,
    /// Sort order.
    pub sort: Option<String>,
}

#[derive(Serialize)]
struct CustomColumnBooksQuery<'a> {
    value: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    per_page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort: Option<&'a str>,
}

/// Parameters for `cwng_set_book_bookmark` (`POST /api/v1/books/<id>/bookmark`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SetBookBookmarkParams {
    /// Numeric Calibre book ID.
    #[serde(skip_serializing)]
    pub book_id: i64,
    /// Book format the bookmark applies to (e.g. `EPUB`, `PDF`).
    pub format: String,
    /// Reader bookmark/CFI/location string.
    pub bookmark: String,
}

/// Action for `cwng_my_library_membership` (`GET`/`PUT`/`DELETE /api/v1/books/<id>/my-library`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MyLibrarySingleAction {
    /// Check whether the book is in the current user's personal library.
    Get,
    /// Add the book to the current user's personal library.
    Add,
    /// Remove the book from the current user's personal library.
    Remove,
}

/// Parameters for `cwng_my_library_membership`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MyLibraryMembershipParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Action to perform: `get`, `add`, or `remove`.
    pub action: MyLibrarySingleAction,
}

/// Batch action for `cwng_batch_my_library` (`POST /api/v1/books/my-library/batch`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MyLibraryBatchAction {
    Add,
    Remove,
}

/// Parameters for `cwng_batch_my_library`.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BatchMyLibraryParams {
    /// Batch action: `add` or `remove`.
    pub action: MyLibraryBatchAction,
    /// List of Calibre book IDs to update.
    pub book_ids: Vec<i64>,
}

/// Parameters for `cwng_list_shelf_available_books` (`GET /api/v1/shelves/<id>/available-books`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShelfAvailableBooksParams {
    /// Numeric shelf ID.
    pub shelf_id: i64,
    /// Optional search query.
    pub q: Option<String>,
    /// 1-based page number.
    pub page: Option<u32>,
}

#[derive(Serialize)]
struct ShelfAvailableBooksQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    q: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<u32>,
}

/// Parameters for `cwng_reorder_shelf` (`POST /api/v1/shelves/<id>/order`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReorderShelfParams {
    /// Numeric shelf ID.
    pub shelf_id: i64,
    /// Ordered list of Calibre book IDs defining the custom shelf order.
    pub order: Vec<i64>,
}

/// Parameters for `cwng_add_series_to_shelf` (`POST /api/v1/shelves/<shelf_id>/series/<series_id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShelfSeriesParams {
    /// Numeric shelf ID.
    pub shelf_id: i64,
    /// Numeric series ID.
    pub series_id: i64,
}

/// Parameters for `cwng_set_magic_shelf_kobo_sync` (`POST /api/v1/magicshelf/<id>/kobo-sync`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetMagicShelfKoboSyncParams {
    /// Numeric magic shelf ID.
    pub shelf_id: i64,
    /// Whether to enable Kobo sync for this magic shelf.
    pub kobo_sync: bool,
}

/// Parameters for `cwng_set_magic_shelf_visibility` (`POST /api/v1/magicshelves/<id>/visibility`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetMagicShelfVisibilityParams {
    /// Numeric magic shelf ID.
    pub shelf_id: i64,
    /// Whether this magic shelf should be visible (`true`) or hidden (`false`).
    pub visible: bool,
}

/// Parameters for `cwng_preview_magic_shelf` (`POST /magicshelf/preview`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct PreviewMagicShelfParams {
    /// Magic shelf rule tree/array matching `cwng_get_magic_shelf_schema`.
    pub rules: Value,
}

async fn resolve_upload_payload(
    filename: Option<String>,
    content_base64: Option<String>,
    file_path: Option<String>,
) -> Result<(String, Vec<u8>), CallToolResult> {
    match (content_base64, file_path) {
        (Some(b64), None) => {
            let name = filename
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    validation_error_result("filename is required when uploading content_base64")
                })?
                .to_owned();
            let bytes = BASE64_STANDARD
                .decode(b64.trim())
                .map_err(|err| validation_error_result(format!("invalid content_base64: {err}")))?;
            if bytes.is_empty() {
                return Err(validation_error_result(
                    "content_base64 decoded to empty bytes",
                ));
            }
            Ok((name, bytes))
        }
        (None, Some(path_str)) => {
            let trimmed = path_str.trim();
            if trimmed.is_empty() {
                return Err(validation_error_result("file_path must not be empty"));
            }
            let path = Path::new(trimmed);
            let bytes = read_local_file(trimmed.to_owned()).await.map_err(|err| {
                validation_error_result(format!("failed to read local file `{trimmed}`: {err}"))
            })?;
            if bytes.is_empty() {
                return Err(validation_error_result(format!(
                    "local file `{trimmed}` is empty"
                )));
            }
            let name = filename
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| path.file_name().and_then(|n| n.to_str()).map(str::to_owned))
                .ok_or_else(|| {
                    validation_error_result("could not determine filename from file_path")
                })?;
            Ok((name, bytes))
        }
        (Some(_), Some(_)) => Err(validation_error_result(
            "provide either content_base64 or file_path, not both",
        )),
        (None, None) => Err(validation_error_result(
            "either content_base64 or file_path must be provided",
        )),
    }
}

#[tool_router(router = cwng_files_router, vis = "pub(crate)")]
impl CalibreMcpServer {
    /// Uploads a new book file to Calibre-Web-NextGen.
    #[tool(
        name = "cwng_upload_book",
        description = "Upload a new ebook file to Calibre-Web-NextGen via multipart upload using either content_base64 (+ filename) or a local file_path (requires role_upload)"
    )]
    pub async fn cwng_upload_book(
        &self,
        Parameters(UploadBookParams {
            filename,
            content_base64,
            file_path,
            content_type,
        }): Parameters<UploadBookParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let (fname, bytes) = match resolve_upload_payload(filename, content_base64, file_path).await
        {
            Ok(pair) => pair,
            Err(err) => return err,
        };
        into_tool_result(
            client
                .upload_file(
                    "/api/v1/upload",
                    "file",
                    &fname,
                    content_type.as_deref(),
                    bytes,
                )
                .await,
        )
    }

    /// Uploads an additional ebook format to an existing book.
    #[tool(
        name = "cwng_add_book_format",
        description = "Upload an additional ebook format file to an existing Calibre-Web-NextGen book using content_base64 (+ filename) or a local file_path (requires role_upload)"
    )]
    pub async fn cwng_add_book_format(
        &self,
        Parameters(AddBookFormatParams {
            book_id,
            filename,
            content_base64,
            file_path,
            content_type,
        }): Parameters<AddBookFormatParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let (fname, bytes) = match resolve_upload_payload(filename, content_base64, file_path).await
        {
            Ok(pair) => pair,
            Err(err) => return err,
        };
        into_tool_result(
            client
                .upload_file(
                    &format!("/api/v1/books/{book_id}/formats"),
                    "file",
                    &fname,
                    content_type.as_deref(),
                    bytes,
                )
                .await,
        )
    }

    /// Downloads a book file, optionally saving it to `output_path` or returning bounded base64.
    #[tool(
        name = "cwng_download_book",
        description = "Download an ebook file from Calibre-Web-NextGen (saves to output_path when provided, returns inline base64 when include_base64=true for files <= 2 MiB, or returns file metadata and download URL)"
    )]
    pub async fn cwng_download_book(
        &self,
        Parameters(DownloadBookParams {
            book_id,
            format,
            output_path,
            include_base64,
        }): Parameters<DownloadBookParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let fmt = match validate_path_segment("format", &format) {
            Ok(f) => f,
            Err(err) => return err,
        };

        let path = format!("/download/{book_id}/{fmt}");
        let file = match client.download_bytes(&path).await {
            Ok(f) => f,
            Err(err) => return client_error_result(err),
        };

        let size_bytes = file.bytes.len();
        let download_url = format!("{}{}", client.base_url().trim_end_matches('/'), path);
        let mut response = Map::new();
        response.insert("book_id".to_string(), json!(book_id));
        response.insert("format".to_string(), json!(fmt));
        response.insert("size_bytes".to_string(), json!(size_bytes));
        response.insert("content_type".to_string(), json!(file.content_type));
        response.insert("filename".to_string(), json!(file.filename));
        response.insert("download_url".to_string(), json!(download_url));

        if let Some(ref dest) = output_path {
            let trimmed = dest.trim();
            if trimmed.is_empty() {
                return validation_error_result("output_path must not be empty");
            }
            if let Err(err) = write_local_file(trimmed.to_owned(), file.bytes.to_vec()).await {
                return validation_error_result(format!(
                    "failed to write downloaded book to `{trimmed}`: {err}"
                ));
            }
            response.insert("saved_to".to_string(), json!(trimmed));
        }

        if include_base64.unwrap_or(false) {
            if size_bytes > MAX_INLINE_DOWNLOAD_BYTES {
                return validation_error_result(format!(
                    "book file is {size_bytes} bytes, exceeding the {MAX_INLINE_DOWNLOAD_BYTES}-byte inline base64 limit; pass output_path to save it to disk instead"
                ));
            }
            response.insert(
                "content_base64".to_string(),
                json!(BASE64_STANDARD.encode(&file.bytes)),
            );
        } else if output_path.is_none() {
            response.insert(
                "note".to_string(),
                json!("Binary content omitted to keep MCP responses bounded. Pass output_path to save to disk or include_base64=true for files <= 2 MiB."),
            );
        }

        json_result(&Value::Object(response))
    }

    /// Exports books as CSV or JSON via `POST /api/v1/books/export`.
    #[tool(
        name = "cwng_export_books",
        description = "Export Calibre-Web-NextGen books as CSV or JSON (optionally filtered by book_ids or filter, and optionally saved to output_path)"
    )]
    pub async fn cwng_export_books(
        &self,
        Parameters(ExportBooksParams {
            format,
            book_ids,
            filter,
            output_path,
        }): Parameters<ExportBooksParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        let mut body = Map::new();
        body.insert("format".to_string(), json!(format));
        if let Some(ids) = book_ids {
            body.insert("book_ids".to_string(), json!(ids));
        }
        if let Some(f) = filter {
            body.insert("filter".to_string(), f);
        }

        let (file, export_count) = match client
            .post_json_download("/api/v1/books/export", &Value::Object(body))
            .await
        {
            Ok(res) => res,
            Err(err) => return client_error_result(err),
        };

        let size_bytes = file.bytes.len();
        let mut response = Map::new();
        response.insert("format".to_string(), json!(format));
        response.insert("size_bytes".to_string(), json!(size_bytes));
        response.insert("content_type".to_string(), json!(file.content_type));
        response.insert("filename".to_string(), json!(file.filename));
        if let Some(count) = export_count {
            response.insert("export_count".to_string(), json!(count));
        }

        if let Some(ref dest) = output_path {
            let trimmed = dest.trim();
            if trimmed.is_empty() {
                return validation_error_result("output_path must not be empty");
            }
            if let Err(err) = write_local_file(trimmed.to_owned(), file.bytes.to_vec()).await {
                return validation_error_result(format!(
                    "failed to write export to `{trimmed}`: {err}"
                ));
            }
            response.insert("saved_to".to_string(), json!(trimmed));
            return json_result(&Value::Object(response));
        }

        if size_bytes > MAX_INLINE_TEXT_EXPORT_BYTES {
            response.insert("truncated".to_string(), json!(true));
            response.insert(
                "note".to_string(),
                json!(format!(
                    "Export is {size_bytes} bytes (exceeds {MAX_INLINE_TEXT_EXPORT_BYTES}-byte inline limit). Pass output_path to save the full export."
                )),
            );
            let preview = String::from_utf8_lossy(&file.bytes[..4096]).into_owned();
            response.insert("preview".to_string(), json!(preview));
            return json_result(&Value::Object(response));
        }

        match format {
            BookExportFormat::Json => {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&file.bytes) {
                    response.insert("data".to_string(), parsed);
                } else {
                    response.insert(
                        "content".to_string(),
                        json!(String::from_utf8_lossy(&file.bytes).into_owned()),
                    );
                }
            }
            BookExportFormat::Csv => {
                response.insert(
                    "content".to_string(),
                    json!(String::from_utf8_lossy(&file.bytes).into_owned()),
                );
            }
        }
        json_result(&Value::Object(response))
    }

    /// Lists annotations/highlights for a book.
    #[tool(
        name = "cwng_list_annotations",
        description = "List all annotations and highlights for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_list_annotations(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/annotations/{book_id}/data.json"))
                .await,
        )
    }

    /// Exports annotations for a book in Markdown, CSV, or JSON format.
    #[tool(
        name = "cwng_export_annotations",
        description = "Export annotations for a Calibre-Web-NextGen book as Markdown (md), CSV (csv), or JSON (json)"
    )]
    pub async fn cwng_export_annotations(
        &self,
        Parameters(ExportAnnotationsParams { book_id, format }): Parameters<
            ExportAnnotationsParams,
        >,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = format!("/annotations/{book_id}/export.{}", format.as_str());
        match format {
            AnnotationExportFormat::Json => into_tool_result(client.get_json(&path).await),
            AnnotationExportFormat::Md | AnnotationExportFormat::Csv => {
                match client.download_bytes(&path).await {
                    Ok(file) => json_result(&json!({
                        "book_id": book_id,
                        "format": format.as_str(),
                        "content_type": file.content_type,
                        "filename": file.filename,
                        "content": String::from_utf8_lossy(&file.bytes).into_owned(),
                    })),
                    Err(err) => client_error_result(err),
                }
            }
        }
    }

    /// Creates a new annotation/highlight on a book.
    #[tool(
        name = "cwng_create_annotation",
        description = "Create a new annotation/highlight on a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_create_annotation(
        &self,
        Parameters(CreateAnnotationParams {
            book_id,
            annotation,
        }): Parameters<CreateAnnotationParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_json_or_ok(&format!("/annotations/{book_id}"), &annotation)
                .await,
        )
    }

    /// Updates an existing annotation on a book.
    #[tool(
        name = "cwng_update_annotation",
        description = "Update an existing annotation/highlight on a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_update_annotation(
        &self,
        Parameters(UpdateAnnotationParams {
            book_id,
            annotation_id,
            patch,
        }): Parameters<UpdateAnnotationParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let ann_id = match validate_path_segment("annotation_id", &annotation_id) {
            Ok(id) => id,
            Err(err) => return err,
        };
        into_tool_result(
            client
                .patch_json_or_ok(&format!("/annotations/{book_id}/{ann_id}"), &patch)
                .await,
        )
    }

    /// Deletes an annotation from a book.
    #[tool(
        name = "cwng_delete_annotation",
        description = "Delete an annotation/highlight from a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_delete_annotation(
        &self,
        Parameters(DeleteAnnotationParams {
            book_id,
            annotation_id,
        }): Parameters<DeleteAnnotationParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let ann_id = match validate_path_segment("annotation_id", &annotation_id) {
            Ok(id) => id,
            Err(err) => return err,
        };
        into_tool_result(
            client
                .delete_or_ok(&format!("/annotations/{book_id}/{ann_id}"))
                .await,
        )
    }

    /// Lists devices registered for annotation syncing.
    #[tool(
        name = "cwng_list_annotation_devices",
        description = "List devices registered for annotation syncing in Calibre-Web-NextGen"
    )]
    pub async fn cwng_list_annotation_devices(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/annotations/devices").await)
    }

    /// Lists custom column definitions configured in Calibre.
    #[tool(
        name = "cwng_list_custom_columns",
        description = "List Calibre custom column definitions configured in Calibre-Web-NextGen"
    )]
    pub async fn cwng_list_custom_columns(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/columns").await)
    }

    /// Gets hierarchical values for a custom column.
    #[tool(
        name = "cwng_get_custom_column_tree",
        description = "Get the hierarchical value tree for a Calibre-Web-NextGen custom column"
    )]
    pub async fn cwng_get_custom_column_tree(
        &self,
        Parameters(CustomColumnIdParams { col_id }): Parameters<CustomColumnIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/api/v1/columns/{col_id}/tree"))
                .await,
        )
    }

    /// Lists paginated books matching a specific custom column value.
    #[tool(
        name = "cwng_list_custom_column_books",
        description = "List paginated books matching a specific custom column value in Calibre-Web-NextGen"
    )]
    pub async fn cwng_list_custom_column_books(
        &self,
        Parameters(CustomColumnBooksParams {
            col_id,
            value,
            page,
            per_page,
            sort,
        }): Parameters<CustomColumnBooksParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let query = CustomColumnBooksQuery {
            value: &value,
            page,
            per_page,
            sort: sort.as_deref(),
        };
        into_tool_result(
            client
                .get_json_query(&format!("/api/v1/columns/{col_id}/books"), &query)
                .await,
        )
    }

    /// Resets the in-progress reading state for a book.
    #[tool(
        name = "cwng_stop_reading",
        description = "Reset the in-progress reading state for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_stop_reading(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/books/{book_id}/stop-reading"))
                .await,
        )
    }

    /// Clears synced reading position for a book.
    #[tool(
        name = "cwng_clear_reading_position",
        description = "Clear the synced reading position for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_clear_reading_position(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/books/{book_id}/clear-position"))
                .await,
        )
    }

    /// Lists synced reading progress sources for a book.
    #[tool(
        name = "cwng_get_reading_sources",
        description = "Get synced reading progress sources (e.g. Kobo, KOReader, web reader) for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_get_reading_sources(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/api/v1/books/{book_id}/reading-sources"))
                .await,
        )
    }

    /// Gets the saved bookmark location for a book.
    #[tool(
        name = "cwng_get_book_bookmark",
        description = "Get the saved reader bookmark location for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_get_book_bookmark(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/api/v1/books/{book_id}/bookmark"))
                .await,
        )
    }

    /// Saves a reader bookmark location for a book.
    #[tool(
        name = "cwng_set_book_bookmark",
        description = "Save a reader bookmark location for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_set_book_bookmark(
        &self,
        Parameters(params): Parameters<SetBookBookmarkParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if params.format.trim().is_empty() || params.bookmark.trim().is_empty() {
            return validation_error_result("format and bookmark must not be empty");
        }
        into_tool_result(
            client
                .post_json_or_ok(
                    &format!("/api/v1/books/{}/bookmark", params.book_id),
                    &params,
                )
                .await,
        )
    }

    /// Gets, adds, or removes a single book's personal library membership.
    #[tool(
        name = "cwng_my_library_membership",
        description = "Check (get), add, or remove a Calibre-Web-NextGen book in the current user's personal library"
    )]
    pub async fn cwng_my_library_membership(
        &self,
        Parameters(MyLibraryMembershipParams { book_id, action }): Parameters<
            MyLibraryMembershipParams,
        >,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = format!("/api/v1/books/{book_id}/my-library");
        match action {
            MyLibrarySingleAction::Get => into_tool_result(client.get_json(&path).await),
            MyLibrarySingleAction::Add => into_tool_result(client.put_empty_or_ok(&path).await),
            MyLibrarySingleAction::Remove => into_tool_result(client.delete_or_ok(&path).await),
        }
    }

    /// Batch adds or removes multiple books in the current user's personal library.
    #[tool(
        name = "cwng_batch_my_library",
        description = "Batch add or remove multiple books in the current user's Calibre-Web-NextGen personal library"
    )]
    pub async fn cwng_batch_my_library(
        &self,
        Parameters(params): Parameters<BatchMyLibraryParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if params.book_ids.is_empty() {
            return validation_error_result("book_ids must not be empty");
        }
        into_tool_result(
            client
                .post_json_or_ok("/api/v1/books/my-library/batch", &params)
                .await,
        )
    }

    /// Lists books eligible to be added to a shelf.
    #[tool(
        name = "cwng_list_shelf_available_books",
        description = "List books eligible to be added to a specific Calibre-Web-NextGen shelf"
    )]
    pub async fn cwng_list_shelf_available_books(
        &self,
        Parameters(ShelfAvailableBooksParams { shelf_id, q, page }): Parameters<
            ShelfAvailableBooksParams,
        >,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let query = ShelfAvailableBooksQuery {
            q: q.as_deref(),
            page,
        };
        into_tool_result(
            client
                .get_json_query(
                    &format!("/api/v1/shelves/{shelf_id}/available-books"),
                    &query,
                )
                .await,
        )
    }

    /// Sets custom book ordering on a shelf.
    #[tool(
        name = "cwng_reorder_shelf",
        description = "Set the custom book ordering for a Calibre-Web-NextGen shelf"
    )]
    pub async fn cwng_reorder_shelf(
        &self,
        Parameters(ReorderShelfParams { shelf_id, order }): Parameters<ReorderShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_json_or_ok(
                    &format!("/api/v1/shelves/{shelf_id}/order"),
                    &json!({ "order": order }),
                )
                .await,
        )
    }

    /// Adds all books from a series to a shelf.
    #[tool(
        name = "cwng_add_series_to_shelf",
        description = "Add an entire series of books to a Calibre-Web-NextGen shelf"
    )]
    pub async fn cwng_add_series_to_shelf(
        &self,
        Parameters(ShelfSeriesParams {
            shelf_id,
            series_id,
        }): Parameters<ShelfSeriesParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/shelves/{shelf_id}/series/{series_id}"))
                .await,
        )
    }

    /// Enables or disables Kobo sync on a magic shelf.
    #[tool(
        name = "cwng_set_magic_shelf_kobo_sync",
        description = "Enable or disable Kobo device sync for a Calibre-Web-NextGen magic shelf"
    )]
    pub async fn cwng_set_magic_shelf_kobo_sync(
        &self,
        Parameters(SetMagicShelfKoboSyncParams {
            shelf_id,
            kobo_sync,
        }): Parameters<SetMagicShelfKoboSyncParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_json_or_ok(
                    &format!("/api/v1/magicshelf/{shelf_id}/kobo-sync"),
                    &json!({ "kobo_sync": kobo_sync }),
                )
                .await,
        )
    }

    /// Shows or hides a magic shelf for the current user.
    #[tool(
        name = "cwng_set_magic_shelf_visibility",
        description = "Show or hide a Calibre-Web-NextGen magic shelf for the current user"
    )]
    pub async fn cwng_set_magic_shelf_visibility(
        &self,
        Parameters(SetMagicShelfVisibilityParams { shelf_id, visible }): Parameters<
            SetMagicShelfVisibilityParams,
        >,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_json_or_ok(
                    &format!("/api/v1/magicshelves/{shelf_id}/visibility"),
                    &json!({ "visible": visible }),
                )
                .await,
        )
    }

    /// Duplicates an existing magic shelf.
    #[tool(
        name = "cwng_duplicate_magic_shelf",
        description = "Duplicate an existing Calibre-Web-NextGen smart/magic shelf"
    )]
    pub async fn cwng_duplicate_magic_shelf(
        &self,
        Parameters(ShelfIdParams { shelf_id }): Parameters<ShelfIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/magicshelf/{shelf_id}/duplicate"))
                .await,
        )
    }

    /// Previews books matching a magic shelf rule definition before saving.
    #[tool(
        name = "cwng_preview_magic_shelf",
        description = "Preview the matching book count and sample for a Calibre-Web-NextGen magic shelf rule definition"
    )]
    pub async fn cwng_preview_magic_shelf(
        &self,
        Parameters(PreviewMagicShelfParams { rules }): Parameters<PreviewMagicShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_json_or_ok("/magicshelf/preview", &json!({ "rules": rules }))
                .await,
        )
    }
}
