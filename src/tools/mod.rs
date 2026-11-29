pub mod cwng_catalog;
pub mod cwng_organization;
pub mod shelfmark;

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::Value;

use crate::clients::ClientError;

/// Wraps a JSON value as a successful MCP text [`CallToolResult`].
pub(crate) fn json_result(value: &Value) -> CallToolResult {
    let text = serde_json::to_string_pretty(value)
        .unwrap_or_else(|err| format!(r#"{{"error":"failed to serialize response: {err}"}}"#));
    CallToolResult::success(vec![ContentBlock::text(text)])
}

/// Converts a [`ClientError`] into an MCP tool error [`CallToolResult`] with an
/// actionable message (including configuration hints when `CWNG_URL` is unset).
pub(crate) fn client_error_result(err: ClientError) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(err.to_string())])
}

/// Returns an MCP tool error [`CallToolResult`] for invalid input parameters.
pub(crate) fn validation_error_result(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

/// Helper to convert a `Result<Value, ClientError>` directly into a [`CallToolResult`].
pub(crate) fn into_tool_result(res: Result<Value, ClientError>) -> CallToolResult {
    match res {
        Ok(val) => json_result(&val),
        Err(err) => client_error_result(err),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::server::CalibreMcpServer;

    #[test]
    fn all_m2_cwng_tools_are_registered_with_descriptions() {
        let catalog_tools = CalibreMcpServer::cwng_catalog_router().list_all();
        let org_tools = CalibreMcpServer::cwng_organization_router().list_all();

        let catalog_names: BTreeSet<_> = catalog_tools.iter().map(|t| t.name.as_ref()).collect();
        let expected_catalog = BTreeSet::from([
            "cwng_list_books",
            "cwng_advanced_search",
            "cwng_get_search_options",
            "cwng_get_book",
            "cwng_get_book_cover",
            "cwng_list_authors",
            "cwng_list_series",
            "cwng_list_tags",
            "cwng_list_publishers",
            "cwng_list_languages",
            "cwng_list_formats",
            "cwng_list_ratings",
            "cwng_list_global_library",
        ]);
        assert_eq!(catalog_names, expected_catalog);

        let org_names: BTreeSet<_> = org_tools.iter().map(|t| t.name.as_ref()).collect();
        let expected_org = BTreeSet::from([
            "cwng_set_read_status",
            "cwng_get_book_rating",
            "cwng_set_book_rating",
            "cwng_get_book_review",
            "cwng_set_book_review",
            "cwng_toggle_archived",
            "cwng_toggle_favorite",
            "cwng_set_hidden",
            "cwng_list_shelves",
            "cwng_get_shelf",
            "cwng_create_shelf",
            "cwng_update_shelf",
            "cwng_delete_shelf",
            "cwng_get_book_shelves",
            "cwng_add_book_to_shelf",
            "cwng_remove_book_from_shelf",
            "cwng_list_magic_shelves",
            "cwng_get_magic_shelf",
            "cwng_get_magic_shelf_schema",
            "cwng_create_magic_shelf",
            "cwng_update_magic_shelf",
            "cwng_delete_magic_shelf",
        ]);
        assert_eq!(org_names, expected_org);

        for tool in catalog_tools.iter().chain(org_tools.iter()) {
            assert!(
                tool.description
                    .as_deref()
                    .is_some_and(|d| !d.trim().is_empty()),
                "tool {} must have a non-empty description",
                tool.name
            );
        }
    }
}
