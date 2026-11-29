use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::server::CalibreMcpServer;
use crate::tools::{
    client_error_result, cwng_catalog::BookIdParams, into_tool_result, validate_path_segment,
    validation_error_result,
};

/// External identifier entry (e.g. `{"type": "isbn", "val": "9780441172719"}`).
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct BookIdentifier {
    /// Identifier scheme/type (e.g. `isbn`, `goodreads`, `google`, `asin`, `doi`).
    #[serde(rename = "type")]
    pub id_type: String,
    /// Identifier value.
    pub val: String,
}

/// How list fields (`authors`, `tags`, `languages`) are applied when updating book metadata.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MetadataListMode {
    /// Replace existing list values with the provided values.
    Replace,
    /// Append the provided values to existing list values.
    Add,
    /// Remove the provided values from existing list values.
    Remove,
}

/// Parameters for `cwng_update_book_metadata` (`POST /api/v1/books/<id>/metadata`).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct UpdateBookMetadataParams {
    /// Numeric Calibre book ID.
    #[serde(skip_serializing)]
    pub book_id: i64,
    /// Updated book title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Author names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authors: Option<Vec<String>>,
    /// Tag/category names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// Series name (pass empty string to clear).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    /// Series index (e.g. `1.0`, `2.5`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_index: Option<f64>,
    /// Publisher name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Publication date string (e.g. `YYYY-MM-DD`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pubdate: Option<String>,
    /// Language codes or names (e.g. `["eng"]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub languages: Option<Vec<String>>,
    /// Catalog/household rating (`0`–`10`, half-stars x 2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<u8>,
    /// Book description / comments (HTML or plain text).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<String>,
    /// Book identifiers (`[{type, val}]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifiers: Option<Vec<BookIdentifier>>,
    /// Optional list update mode for multi-value fields (`replace`, `add`, or `remove`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list_mode: Option<MetadataListMode>,
    /// Optional custom column values (e.g. `{"custom_column_1": "value"}`) merged into the request body.
    #[serde(default, skip_serializing)]
    pub custom_columns: Option<Map<String, Value>>,
}

/// Supported fields for `cwng_metadata_typeahead` (`GET /api/v1/metadata/typeahead/<field>`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TypeaheadField {
    Tags,
    Authors,
    Series,
    Publishers,
    Languages,
}

impl TypeaheadField {
    fn as_str(self) -> &'static str {
        match self {
            Self::Tags => "tags",
            Self::Authors => "authors",
            Self::Series => "series",
            Self::Publishers => "publishers",
            Self::Languages => "languages",
        }
    }
}

/// Parameters for `cwng_metadata_typeahead`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MetadataTypeaheadParams {
    /// Metadata field to autocomplete: `tags`, `authors`, `series`, `publishers`, or `languages`.
    pub field: TypeaheadField,
    /// Prefix or substring query string.
    pub q: String,
}

#[derive(Serialize)]
struct QueryParam<'a> {
    q: &'a str,
}

/// Parameters for `cwng_search_external_metadata` (`POST /metadata/search`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SearchExternalMetadataParams {
    /// Search query (title, author, ISBN, etc.).
    pub query: String,
    /// Optional locale hint (e.g. `en`, `fr`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

/// Parameters for `cwng_set_book_cover` (`POST /api/v1/books/<id>/cover`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetBookCoverParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Remote image URL for CWNG to fetch as the book cover (mutually exclusive with `image_base64`).
    pub url: Option<String>,
    /// Base64-encoded cover image bytes to upload (mutually exclusive with `url`).
    pub image_base64: Option<String>,
    /// Optional filename when uploading `image_base64` (defaults to `cover.jpg`).
    pub filename: Option<String>,
    /// Optional MIME content type when uploading `image_base64` (defaults to `image/jpeg`).
    pub content_type: Option<String>,
}

/// Parameters for `cwng_convert_book` (`POST /api/v1/books/<id>/convert`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConvertBookParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Source format currently present on the book (e.g. `AZW3`, `MOBI`, `EPUB`).
    pub from_format: String,
    /// Target format to convert to (e.g. `EPUB`, `KEPUB`, `PDF`).
    pub to_format: String,
}

/// Parameters for `cwng_delete_book_format` (`POST /api/v1/books/<id>/formats/<fmt>/delete`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteBookFormatParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Format to delete (e.g. `MOBI`, `AZW3`, `PDF`).
    pub format: String,
}

/// Parameters for `cwng_send_to_ereader` (`POST /api/v1/books/<id>/send`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendToEreaderParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Ebook format to send (e.g. `EPUB`, `KEPUB`, `PDF`).
    pub format: String,
    /// Whether CWNG should convert the book if needed before sending.
    pub convert: Option<bool>,
    /// Optional comma-separated recipient email addresses (defaults to the current user's e-reader email).
    pub emails: Option<String>,
}

/// Parameters for `cwng_queue_device_delivery` (`POST /api/v1/books/<id>/device-deliveries`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct QueueDeviceDeliveryParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Public device ID of the registered e-reader.
    pub device_id: String,
}

/// Parameters for `cwng_rename_tag` (`POST /api/v1/tags/<id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct RenameTagParams {
    /// Numeric tag ID.
    pub tag_id: i64,
    /// New tag name.
    pub name: String,
    /// If true and a tag with `name` already exists, merge into it instead of returning HTTP 409.
    pub merge: Option<bool>,
}

/// Parameters for `cwng_delete_tag` (`DELETE /api/v1/tags/<id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TagIdParams {
    /// Numeric tag ID.
    pub tag_id: i64,
}

#[tool_router(router = cwng_metadata_router, vis = "pub(crate)")]
impl CalibreMcpServer {
    /// Gets the editable metadata form snapshot for a book.
    #[tool(
        name = "cwng_get_book_metadata",
        description = "Get the editable metadata snapshot for a Calibre-Web-NextGen book (requires role_edit)"
    )]
    pub async fn cwng_get_book_metadata(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/api/v1/books/{book_id}/metadata"))
                .await,
        )
    }

    /// Updates metadata fields for a book.
    #[tool(
        name = "cwng_update_book_metadata",
        description = "Update metadata for a Calibre-Web-NextGen book (title, authors, tags, series, series_index, publisher, pubdate, languages, rating, comments, identifiers, custom_columns, list_mode)"
    )]
    pub async fn cwng_update_book_metadata(
        &self,
        Parameters(mut params): Parameters<UpdateBookMetadataParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        if let Some(r) = params.rating
            && r > 10
        {
            return validation_error_result(format!(
                "invalid rating {r}: must be between 0 and 10 (half-stars x 2)"
            ));
        }

        let book_id = params.book_id;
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
        if payload.is_empty() {
            return validation_error_result(
                "at least one metadata field must be provided to update",
            );
        }

        into_tool_result(
            client
                .post_json_or_ok(
                    &format!("/api/v1/books/{book_id}/metadata"),
                    &Value::Object(payload),
                )
                .await,
        )
    }

    /// Autocompletes existing metadata values for a field.
    #[tool(
        name = "cwng_metadata_typeahead",
        description = "Get autocomplete suggestions for existing Calibre-Web-NextGen metadata values (tags, authors, series, publishers, languages)"
    )]
    pub async fn cwng_metadata_typeahead(
        &self,
        Parameters(MetadataTypeaheadParams { field, q }): Parameters<MetadataTypeaheadParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json_query(
                    &format!("/api/v1/metadata/typeahead/{}", field.as_str()),
                    &QueryParam { q: &q },
                )
                .await,
        )
    }

    /// Extracts ISBN-13 candidates from a book's stored files.
    #[tool(
        name = "cwng_extract_isbn_candidates",
        description = "Extract ISBN-13 candidates from a Calibre-Web-NextGen book's stored ebook files (requires role_edit)"
    )]
    pub async fn cwng_extract_isbn_candidates(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/books/{book_id}/isbn-candidates"))
                .await,
        )
    }

    /// Lists configured external metadata providers.
    #[tool(
        name = "cwng_list_metadata_providers",
        description = "List configured external metadata search providers in Calibre-Web-NextGen"
    )]
    pub async fn cwng_list_metadata_providers(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/metadata/provider").await)
    }

    /// Searches enabled external metadata providers (Google Books, OpenLibrary, etc.).
    #[tool(
        name = "cwng_search_external_metadata",
        description = "Search enabled external metadata providers in Calibre-Web-NextGen by title, author, or ISBN"
    )]
    pub async fn cwng_search_external_metadata(
        &self,
        Parameters(params): Parameters<SearchExternalMetadataParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        if params.query.trim().is_empty() {
            return validation_error_result("query must not be empty");
        }
        into_tool_result(client.post_json_or_ok("/metadata/search", &params).await)
    }

    /// Sets a book's cover image from a remote URL or base64-encoded image upload.
    #[tool(
        name = "cwng_set_book_cover",
        description = "Set a Calibre-Web-NextGen book's cover image from either a remote URL (url) or base64-encoded image bytes (image_base64)"
    )]
    pub async fn cwng_set_book_cover(
        &self,
        Parameters(SetBookCoverParams {
            book_id,
            url,
            image_base64,
            filename,
            content_type,
        }): Parameters<SetBookCoverParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };

        let path = format!("/api/v1/books/{book_id}/cover");
        match (url, image_base64) {
            (Some(u), None) => {
                let trimmed = u.trim();
                if trimmed.is_empty() {
                    return validation_error_result("cover url must not be empty");
                }
                into_tool_result(
                    client
                        .post_json_or_ok(&path, &json!({ "url": trimmed }))
                        .await,
                )
            }
            (None, Some(b64)) => {
                let bytes = match BASE64_STANDARD.decode(b64.trim()) {
                    Ok(b) if !b.is_empty() => b,
                    Ok(_) => return validation_error_result("image_base64 decoded to empty bytes"),
                    Err(err) => {
                        return validation_error_result(format!("invalid image_base64: {err}"));
                    }
                };
                let fname = filename
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("cover.jpg");
                let mime = content_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("image/jpeg");
                into_tool_result(
                    client
                        .upload_file(&path, "file", fname, Some(mime), bytes)
                        .await,
                )
            }
            (Some(_), Some(_)) => {
                validation_error_result("provide either url or image_base64, not both")
            }
            (None, None) => validation_error_result("either url or image_base64 must be provided"),
        }
    }

    /// Triggers an asynchronous ebook format conversion job.
    #[tool(
        name = "cwng_convert_book",
        description = "Queue an ebook format conversion (e.g. AZW3 -> EPUB) for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_convert_book(
        &self,
        Parameters(ConvertBookParams {
            book_id,
            from_format,
            to_format,
        }): Parameters<ConvertBookParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let from = from_format.trim();
        let to = to_format.trim();
        if from.is_empty() || to.is_empty() {
            return validation_error_result("from_format and to_format must not be empty");
        }
        if from.eq_ignore_ascii_case(to) {
            return validation_error_result("from_format and to_format must be different");
        }
        into_tool_result(
            client
                .post_json(
                    &format!("/api/v1/books/{book_id}/convert"),
                    &json!({ "from": from, "to": to }),
                )
                .await,
        )
    }

    /// Permanently deletes a book and all of its files from the library.
    #[tool(
        name = "cwng_delete_book",
        description = "Delete a book and all of its stored files from Calibre-Web-NextGen (requires role_delete_books)"
    )]
    pub async fn cwng_delete_book(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/books/{book_id}/delete"))
                .await,
        )
    }

    /// Deletes a single ebook format from a book.
    #[tool(
        name = "cwng_delete_book_format",
        description = "Delete a single file format (e.g. MOBI, AZW3) from a Calibre-Web-NextGen book (requires role_delete_books)"
    )]
    pub async fn cwng_delete_book_format(
        &self,
        Parameters(DeleteBookFormatParams { book_id, format }): Parameters<DeleteBookFormatParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let fmt = match validate_path_segment("format", &format) {
            Ok(f) => f,
            Err(err) => return err,
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/books/{book_id}/formats/{fmt}/delete"))
                .await,
        )
    }

    /// Sends a book via email to a Kindle/e-reader address.
    #[tool(
        name = "cwng_send_to_ereader",
        description = "Send a Calibre-Web-NextGen book via email to the user's configured e-reader/Kindle address or explicit recipient emails"
    )]
    pub async fn cwng_send_to_ereader(
        &self,
        Parameters(SendToEreaderParams {
            book_id,
            format,
            convert,
            emails,
        }): Parameters<SendToEreaderParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let fmt = format.trim();
        if fmt.is_empty() {
            return validation_error_result("format must not be empty");
        }
        let mut body = Map::new();
        body.insert("format".to_string(), json!(fmt));
        if let Some(c) = convert {
            body.insert("convert".to_string(), json!(c));
        }
        if let Some(e) = emails {
            let trimmed = e.trim();
            if !trimmed.is_empty() {
                body.insert("emails".to_string(), json!(trimmed));
            }
        }
        into_tool_result(
            client
                .post_json_or_ok(
                    &format!("/api/v1/books/{book_id}/send"),
                    &Value::Object(body),
                )
                .await,
        )
    }

    /// Lists available e-reader send recipients (admin-visible list of other users' e-reader emails).
    #[tool(
        name = "cwng_list_send_recipients",
        description = "List available e-reader email recipients in Calibre-Web-NextGen (returns other users' e-reader emails for admins)"
    )]
    pub async fn cwng_list_send_recipients(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/send-recipients").await)
    }

    /// Queues a pull delivery of a book to a registered e-reader device.
    #[tool(
        name = "cwng_queue_device_delivery",
        description = "Queue a pull delivery of a Calibre-Web-NextGen book to a registered e-reader device by public device ID"
    )]
    pub async fn cwng_queue_device_delivery(
        &self,
        Parameters(QueueDeviceDeliveryParams { book_id, device_id }): Parameters<
            QueueDeviceDeliveryParams,
        >,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let device = device_id.trim();
        if device.is_empty() {
            return validation_error_result("device_id must not be empty");
        }
        into_tool_result(
            client
                .post_json_or_ok(
                    &format!("/api/v1/books/{book_id}/device-deliveries"),
                    &json!({ "device": device }),
                )
                .await,
        )
    }

    /// Renames (or merges) a tag/category.
    #[tool(
        name = "cwng_rename_tag",
        description = "Rename a tag in Calibre-Web-NextGen (set merge=true to merge into an existing tag with the same name; requires role_edit)"
    )]
    pub async fn cwng_rename_tag(
        &self,
        Parameters(RenameTagParams {
            tag_id,
            name,
            merge,
        }): Parameters<RenameTagParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return validation_error_result("tag name must not be empty");
        }
        let mut body = Map::new();
        body.insert("name".to_string(), json!(trimmed));
        if let Some(m) = merge {
            body.insert("merge".to_string(), json!(m));
        }
        into_tool_result(
            client
                .post_json(&format!("/api/v1/tags/{tag_id}"), &Value::Object(body))
                .await,
        )
    }

    /// Deletes a tag/category from the library.
    #[tool(
        name = "cwng_delete_tag",
        description = "Delete a tag/category from Calibre-Web-NextGen (requires role_edit)"
    )]
    pub async fn cwng_delete_tag(
        &self,
        Parameters(TagIdParams { tag_id }): Parameters<TagIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.delete_or_ok(&format!("/api/v1/tags/{tag_id}")).await)
    }
}
