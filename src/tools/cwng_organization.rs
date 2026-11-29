use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::server::CalibreMcpServer;
use crate::tools::{
    client_error_result, cwng_catalog::BookIdParams, into_tool_result, validation_error_result,
};

/// Reading status values accepted by `POST /api/v1/books/<id>/read-status`.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReadStatus {
    Unread,
    InProgress,
    Finished,
    DidNotFinish,
    OnHold,
}

/// Parameters for `cwng_set_read_status`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetReadStatusParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Target reading status: `unread`, `in_progress`, `finished`, `did_not_finish`, or `on_hold`.
    pub status: ReadStatus,
}

/// Parameters for `cwng_set_book_rating`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetBookRatingParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Personal rating from `0` to `10` (half-stars x 2, e.g. `8` = 4 stars), or `null`/omitted to clear the rating.
    pub rating: Option<u8>,
}

/// Parameters for `cwng_set_book_review`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetBookReviewParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Review text to save, or `null`/omitted to delete the personal review.
    pub review: Option<String>,
}

/// Parameters for `cwng_set_hidden`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetHiddenParams {
    /// Numeric Calibre book ID.
    pub book_id: i64,
    /// Explicit hidden state (`true` to hide, `false` to unhide); omit to let CWNG toggle.
    pub hidden: Option<bool>,
}

/// Parameters for `cwng_get_shelf` (`GET /api/v1/shelves/<id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetShelfParams {
    /// Numeric shelf ID.
    pub shelf_id: i64,
    /// 1-based page number.
    pub page: Option<u32>,
    /// Number of books per page.
    pub per_page: Option<u32>,
    /// Sort order for books in the shelf.
    pub sort: Option<String>,
}

#[derive(Serialize)]
struct ShelfPageQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    per_page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    select_all: Option<bool>,
}

/// Parameters for `cwng_create_shelf` (`POST /api/v1/shelves`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CreateShelfParams {
    /// Display name of the new shelf.
    pub name: String,
    /// Whether the shelf is public (visible to other users).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_public: Option<bool>,
}

/// Parameters for `cwng_update_shelf` (`POST /api/v1/shelves/<id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateShelfParams {
    /// Numeric shelf ID.
    pub shelf_id: i64,
    /// New display name of the shelf.
    pub name: String,
    /// Optional public visibility flag.
    pub is_public: Option<bool>,
}

/// Parameters referencing a single shelf ID.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShelfIdParams {
    /// Numeric shelf ID.
    pub shelf_id: i64,
}

/// Parameters referencing a shelf and a book.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShelfBookParams {
    /// Numeric shelf ID.
    pub shelf_id: i64,
    /// Numeric Calibre book ID.
    pub book_id: i64,
}

/// Parameters for `cwng_list_magic_shelves` (`GET /api/v1/magicshelves`).
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ListMagicShelvesParams {
    /// When true, passes `manage=1` to include hidden magic shelves.
    pub include_hidden: Option<bool>,
}

/// Parameters for `cwng_get_magic_shelf` (`GET /api/v1/magicshelf/<id>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetMagicShelfParams {
    /// Numeric magic shelf ID.
    pub shelf_id: i64,
    /// 1-based page number.
    pub page: Option<u32>,
    /// Number of books per page.
    pub per_page: Option<u32>,
    /// Sort order for matching books.
    pub sort: Option<String>,
    /// When true, returns matching IDs across all pages.
    pub select_all: Option<bool>,
}

/// Parameters for `cwng_create_magic_shelf` (`POST /magicshelf`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CreateMagicShelfParams {
    /// Display name of the smart/magic shelf.
    pub name: String,
    /// Magic shelf rule tree/array matching `cwng_get_magic_shelf_schema`.
    pub rules: Value,
    /// Optional icon identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Whether the magic shelf is public.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_public: Option<bool>,
    /// Whether to sync this magic shelf with Kobo devices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kobo_sync: Option<bool>,
}

/// Parameters for `cwng_update_magic_shelf` (`POST /magicshelf/<id>/edit`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateMagicShelfParams {
    /// Numeric magic shelf ID.
    pub shelf_id: i64,
    /// Updated display name of the smart/magic shelf.
    pub name: String,
    /// Updated magic shelf rule tree/array matching `cwng_get_magic_shelf_schema`.
    pub rules: Value,
    /// Optional icon identifier.
    pub icon: Option<String>,
    /// Whether the magic shelf is public.
    pub is_public: Option<bool>,
    /// Whether to sync this magic shelf with Kobo devices.
    pub kobo_sync: Option<bool>,
}

#[tool_router(router = cwng_organization_router, vis = "pub(crate)")]
impl CalibreMcpServer {
    /// Sets the reading status of a book.
    #[tool(
        name = "cwng_set_read_status",
        description = "Set the reading status of a Calibre-Web-NextGen book (unread, in_progress, finished, did_not_finish, on_hold)"
    )]
    pub async fn cwng_set_read_status(
        &self,
        Parameters(SetReadStatusParams { book_id, status }): Parameters<SetReadStatusParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_json(
                    &format!("/api/v1/books/{book_id}/read-status"),
                    &json!({ "status": status }),
                )
                .await,
        )
    }

    /// Gets the current user's personal rating for a book.
    #[tool(
        name = "cwng_get_book_rating",
        description = "Get the current user's personal rating (0-10 half-star scale) for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_get_book_rating(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/api/v1/books/{book_id}/rating"))
                .await,
        )
    }

    /// Sets or clears the current user's personal rating for a book.
    #[tool(
        name = "cwng_set_book_rating",
        description = "Set (0-10 half-stars x 2) or clear (null/omitted) the current user's personal rating for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_set_book_rating(
        &self,
        Parameters(SetBookRatingParams { book_id, rating }): Parameters<SetBookRatingParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = format!("/api/v1/books/{book_id}/rating");
        match rating {
            Some(r) if r > 10 => validation_error_result(format!(
                "invalid rating {r}: must be between 0 and 10 (half-stars x 2)"
            )),
            Some(r) => into_tool_result(client.put_json(&path, &json!({ "rating": r })).await),
            None => into_tool_result(client.delete_or_ok(&path).await),
        }
    }

    /// Gets the current user's personal review for a book.
    #[tool(
        name = "cwng_get_book_review",
        description = "Get the current user's personal review for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_get_book_review(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/api/v1/books/{book_id}/review"))
                .await,
        )
    }

    /// Sets or deletes the current user's personal review for a book.
    #[tool(
        name = "cwng_set_book_review",
        description = "Set or delete (null/omitted) the current user's personal review for a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_set_book_review(
        &self,
        Parameters(SetBookReviewParams { book_id, review }): Parameters<SetBookReviewParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = format!("/api/v1/books/{book_id}/review");
        match review {
            Some(text) => {
                into_tool_result(client.put_json(&path, &json!({ "review": text })).await)
            }
            None => into_tool_result(client.delete_or_ok(&path).await),
        }
    }

    /// Toggles the archived state of a book.
    #[tool(
        name = "cwng_toggle_archived",
        description = "Toggle the archived state (archive/unarchive) of a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_toggle_archived(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty(&format!("/api/v1/books/{book_id}/archived"))
                .await,
        )
    }

    /// Toggles the favorite state of a book.
    #[tool(
        name = "cwng_toggle_favorite",
        description = "Toggle the favorite state of a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_toggle_favorite(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty(&format!("/api/v1/books/{book_id}/favorite"))
                .await,
        )
    }

    /// Sets or toggles the hidden state of a book.
    #[tool(
        name = "cwng_set_hidden",
        description = "Set (or toggle when hidden is omitted) the hidden state of a Calibre-Web-NextGen book"
    )]
    pub async fn cwng_set_hidden(
        &self,
        Parameters(SetHiddenParams { book_id, hidden }): Parameters<SetHiddenParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let body = match hidden {
            Some(h) => json!({ "hidden": h }),
            None => json!({}),
        };
        into_tool_result(
            client
                .post_json_or_ok(&format!("/api/v1/books/{book_id}/hidden"), &body)
                .await,
        )
    }

    /// Lists all shelves visible to the current user.
    #[tool(
        name = "cwng_list_shelves",
        description = "List all shelves visible to the current user in Calibre-Web-NextGen"
    )]
    pub async fn cwng_list_shelves(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/shelves").await)
    }

    /// Gets shelf metadata and its paginated books.
    #[tool(
        name = "cwng_get_shelf",
        description = "Get metadata and paginated books for a specific Calibre-Web-NextGen shelf"
    )]
    pub async fn cwng_get_shelf(
        &self,
        Parameters(GetShelfParams {
            shelf_id,
            page,
            per_page,
            sort,
        }): Parameters<GetShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let query = ShelfPageQuery {
            page,
            per_page,
            sort: sort.as_deref(),
            select_all: None,
        };
        into_tool_result(
            client
                .get_json_query(&format!("/api/v1/shelves/{shelf_id}"), &query)
                .await,
        )
    }

    /// Creates a new shelf.
    #[tool(
        name = "cwng_create_shelf",
        description = "Create a new shelf in Calibre-Web-NextGen"
    )]
    pub async fn cwng_create_shelf(
        &self,
        Parameters(params): Parameters<CreateShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.post_json("/api/v1/shelves", &params).await)
    }

    /// Updates an existing shelf's name or visibility.
    #[tool(
        name = "cwng_update_shelf",
        description = "Update an existing Calibre-Web-NextGen shelf's name or public visibility"
    )]
    pub async fn cwng_update_shelf(
        &self,
        Parameters(UpdateShelfParams {
            shelf_id,
            name,
            is_public,
        }): Parameters<UpdateShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let body = CreateShelfParams { name, is_public };
        into_tool_result(
            client
                .post_json(&format!("/api/v1/shelves/{shelf_id}"), &body)
                .await,
        )
    }

    /// Deletes a shelf.
    #[tool(
        name = "cwng_delete_shelf",
        description = "Delete a Calibre-Web-NextGen shelf by ID"
    )]
    pub async fn cwng_delete_shelf(
        &self,
        Parameters(ShelfIdParams { shelf_id }): Parameters<ShelfIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/shelves/{shelf_id}/delete"))
                .await,
        )
    }

    /// Lists all shelves containing a specific book.
    #[tool(
        name = "cwng_get_book_shelves",
        description = "List all Calibre-Web-NextGen shelves containing a specific book"
    )]
    pub async fn cwng_get_book_shelves(
        &self,
        Parameters(BookIdParams { book_id }): Parameters<BookIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .get_json(&format!("/api/v1/books/{book_id}/shelves"))
                .await,
        )
    }

    /// Adds a book to a shelf.
    #[tool(
        name = "cwng_add_book_to_shelf",
        description = "Add a book to a Calibre-Web-NextGen shelf"
    )]
    pub async fn cwng_add_book_to_shelf(
        &self,
        Parameters(ShelfBookParams { shelf_id, book_id }): Parameters<ShelfBookParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/shelves/{shelf_id}/books/{book_id}"))
                .await,
        )
    }

    /// Removes a book from a shelf.
    #[tool(
        name = "cwng_remove_book_from_shelf",
        description = "Remove a book from a Calibre-Web-NextGen shelf"
    )]
    pub async fn cwng_remove_book_from_shelf(
        &self,
        Parameters(ShelfBookParams { shelf_id, book_id }): Parameters<ShelfBookParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!(
                    "/api/v1/shelves/{shelf_id}/books/{book_id}/delete"
                ))
                .await,
        )
    }

    /// Lists smart/magic shelves.
    #[tool(
        name = "cwng_list_magic_shelves",
        description = "List smart (magic) shelves in Calibre-Web-NextGen; set include_hidden=true to include hidden shelves"
    )]
    pub async fn cwng_list_magic_shelves(
        &self,
        Parameters(ListMagicShelvesParams { include_hidden }): Parameters<ListMagicShelvesParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let res = if include_hidden.unwrap_or(false) {
            client
                .get_json_query("/api/v1/magicshelves", &[("manage", "1")])
                .await
        } else {
            client.get_json("/api/v1/magicshelves").await
        };
        into_tool_result(res)
    }

    /// Gets a smart/magic shelf's metadata, rules, and paginated matching books.
    #[tool(
        name = "cwng_get_magic_shelf",
        description = "Get a Calibre-Web-NextGen smart (magic) shelf's metadata, rules, and paginated matching books"
    )]
    pub async fn cwng_get_magic_shelf(
        &self,
        Parameters(GetMagicShelfParams {
            shelf_id,
            page,
            per_page,
            sort,
            select_all,
        }): Parameters<GetMagicShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let query = ShelfPageQuery {
            page,
            per_page,
            sort: sort.as_deref(),
            select_all,
        };
        into_tool_result(
            client
                .get_json_query(&format!("/api/v1/magicshelf/{shelf_id}"), &query)
                .await,
        )
    }

    /// Gets the rule schema (supported fields and operators) for smart/magic shelves.
    #[tool(
        name = "cwng_get_magic_shelf_schema",
        description = "Get the field and operator rule schema for Calibre-Web-NextGen smart (magic) shelves"
    )]
    pub async fn cwng_get_magic_shelf_schema(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/magicshelves/rule-schema").await)
    }

    /// Creates a new smart/magic shelf via CWNG's legacy `/magicshelf` route.
    #[tool(
        name = "cwng_create_magic_shelf",
        description = "Create a new smart (magic) shelf in Calibre-Web-NextGen (uses legacy /magicshelf route with session+CSRF)"
    )]
    pub async fn cwng_create_magic_shelf(
        &self,
        Parameters(params): Parameters<CreateMagicShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.post_json_or_ok("/magicshelf", &params).await)
    }

    /// Updates an existing smart/magic shelf via CWNG's legacy `/magicshelf/<id>/edit` route.
    #[tool(
        name = "cwng_update_magic_shelf",
        description = "Update an existing smart (magic) shelf in Calibre-Web-NextGen (uses legacy /magicshelf/<id>/edit route with session+CSRF)"
    )]
    pub async fn cwng_update_magic_shelf(
        &self,
        Parameters(UpdateMagicShelfParams {
            shelf_id,
            name,
            rules,
            icon,
            is_public,
            kobo_sync,
        }): Parameters<UpdateMagicShelfParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let body = CreateMagicShelfParams {
            name,
            rules,
            icon,
            is_public,
            kobo_sync,
        };
        into_tool_result(
            client
                .post_json_or_ok(&format!("/magicshelf/{shelf_id}/edit"), &body)
                .await,
        )
    }

    /// Deletes a smart/magic shelf via CWNG's legacy `/magicshelf/<id>/delete` route.
    #[tool(
        name = "cwng_delete_magic_shelf",
        description = "Delete a smart (magic) shelf in Calibre-Web-NextGen by ID (uses legacy /magicshelf/<id>/delete route with session+CSRF)"
    )]
    pub async fn cwng_delete_magic_shelf(
        &self,
        Parameters(ShelfIdParams { shelf_id }): Parameters<ShelfIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/magicshelf/{shelf_id}/delete"))
                .await,
        )
    }
}
