pub mod cwng_admin;
pub mod cwng_catalog;
pub mod cwng_files;
pub mod cwng_metadata;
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

/// Validates a single URL path segment (non-empty, no slashes, query/fragment delimiters, or `..`).
pub(crate) fn validate_path_segment<'a>(
    name: &str,
    value: &'a str,
) -> Result<&'a str, CallToolResult> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(validation_error_result(format!("{name} must not be empty")));
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains("..")
    {
        return Err(validation_error_result(format!(
            "invalid {name} `{trimmed}`: must be a single path segment without `/`, `\\`, `?`, `#`, or `..`"
        )));
    }
    Ok(trimmed)
}

/// Validates a relative URL subpath (non-empty after trimming leading `/`, no `..`, `\`, `?`, or `#`).
pub(crate) fn validate_subpath(name: &str, value: &str) -> Result<String, CallToolResult> {
    let trimmed = value.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return Err(validation_error_result(format!("{name} must not be empty")));
    }
    if trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.split('/').any(|seg| seg.is_empty() || seg == "..")
    {
        return Err(validation_error_result(format!(
            "invalid {name} `{value}`: must be a clean relative path without `..`, `\\`, `?`, or `#`"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Reads a local file off the async runtime using `spawn_blocking`.
pub(crate) async fn read_local_file(path: String) -> Result<Vec<u8>, std::io::Error> {
    tokio::task::spawn_blocking(move || std::fs::read(&path))
        .await
        .map_err(std::io::Error::other)?
}

/// Writes bytes to a local file off the async runtime using `spawn_blocking`.
pub(crate) async fn write_local_file(path: String, bytes: Vec<u8>) -> Result<(), std::io::Error> {
    tokio::task::spawn_blocking(move || std::fs::write(&path, &bytes))
        .await
        .map_err(std::io::Error::other)?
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

    #[test]
    fn all_m3_cwng_tools_are_registered_with_descriptions() {
        let metadata_tools = CalibreMcpServer::cwng_metadata_router().list_all();
        let files_tools = CalibreMcpServer::cwng_files_router().list_all();
        let admin_tools = CalibreMcpServer::cwng_admin_router().list_all();

        let metadata_names: BTreeSet<_> = metadata_tools.iter().map(|t| t.name.as_ref()).collect();
        let expected_metadata = BTreeSet::from([
            "cwng_get_book_metadata",
            "cwng_update_book_metadata",
            "cwng_metadata_typeahead",
            "cwng_extract_isbn_candidates",
            "cwng_list_metadata_providers",
            "cwng_search_external_metadata",
            "cwng_set_book_cover",
            "cwng_convert_book",
            "cwng_delete_book",
            "cwng_delete_book_format",
            "cwng_send_to_ereader",
            "cwng_list_send_recipients",
            "cwng_queue_device_delivery",
            "cwng_rename_tag",
            "cwng_delete_tag",
        ]);
        assert_eq!(metadata_names, expected_metadata);

        let files_names: BTreeSet<_> = files_tools.iter().map(|t| t.name.as_ref()).collect();
        let expected_files = BTreeSet::from([
            "cwng_upload_book",
            "cwng_add_book_format",
            "cwng_download_book",
            "cwng_export_books",
            "cwng_list_annotations",
            "cwng_export_annotations",
            "cwng_create_annotation",
            "cwng_update_annotation",
            "cwng_delete_annotation",
            "cwng_list_annotation_devices",
            "cwng_list_custom_columns",
            "cwng_get_custom_column_tree",
            "cwng_list_custom_column_books",
            "cwng_stop_reading",
            "cwng_clear_reading_position",
            "cwng_get_reading_sources",
            "cwng_get_book_bookmark",
            "cwng_set_book_bookmark",
            "cwng_my_library_membership",
            "cwng_batch_my_library",
            "cwng_list_shelf_available_books",
            "cwng_reorder_shelf",
            "cwng_add_series_to_shelf",
            "cwng_set_magic_shelf_kobo_sync",
            "cwng_set_magic_shelf_visibility",
            "cwng_duplicate_magic_shelf",
            "cwng_preview_magic_shelf",
        ]);
        assert_eq!(files_names, expected_files);

        let admin_names: BTreeSet<_> = admin_tools.iter().map(|t| t.name.as_ref()).collect();
        let expected_admin = BTreeSet::from([
            "cwng_list_tasks",
            "cwng_cancel_task",
            "cwng_get_library_stats",
            "cwng_list_duplicates",
            "cwng_trigger_duplicate_scan",
            "cwng_list_notices",
            "cwng_dismiss_notice",
            "cwng_list_scheduled_jobs",
            "cwng_export_cwa_stats_csv",
            "cwng_get_current_user",
            "cwng_get_auth_config",
            "cwng_get_account",
            "cwng_update_account",
            "cwng_manage_kobo_sync_token",
            "cwng_koreader_devices",
            "cwng_device_sleep_screen",
            "cwng_admin_list_users",
            "cwng_admin_request",
        ]);
        assert_eq!(admin_names, expected_admin);

        for tool in metadata_tools
            .iter()
            .chain(files_tools.iter())
            .chain(admin_tools.iter())
        {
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
