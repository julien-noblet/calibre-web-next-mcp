use reqwest::Method;
use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::server::CalibreMcpServer;
use crate::tools::{
    client_error_result, cwng_files::MAX_INLINE_TEXT_EXPORT_BYTES, into_tool_result, json_result,
    validate_path_segment, validate_subpath, validation_error_result, write_local_file,
};

/// Parameters for `cwng_cancel_task` (`POST /api/v1/tasks/<task_id>/cancel`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TaskIdParams {
    /// Background task ID (from `cwng_list_tasks` or `cwng_convert_book`).
    pub task_id: String,
}

/// Parameters for `cwng_dismiss_notice` (`POST /api/v1/notices/<notice_id>/dismiss`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct NoticeIdParams {
    /// Numeric notice/banner ID (from `cwng_list_notices`).
    pub notice_id: i64,
}

/// Parameters for `cwng_export_cwa_stats_csv` (`GET /cwa-stats-export-csv/<tab_name>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportCwaStatsCsvParams {
    /// CWA statistics tab name (e.g. `enforcement`, `import`, `conversion`).
    pub tab_name: String,
    /// Optional local file path to save the CSV export.
    pub output_path: Option<String>,
}

/// Account section for `cwng_update_account` (`POST /api/v1/account/<section>`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AccountSection {
    Profile,
    Password,
    Preferences,
    Sidebar,
    LibraryMode,
    AppPasswords,
}

impl AccountSection {
    fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Password => "password",
            Self::Preferences => "preferences",
            Self::Sidebar => "sidebar",
            Self::LibraryMode => "library-mode",
            Self::AppPasswords => "app-passwords",
        }
    }
}

/// Parameters for `cwng_update_account` (`POST /api/v1/account/<section>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateAccountParams {
    /// Account settings section: `profile`, `password`, `preferences`, `sidebar`, `library-mode`, or `app-passwords`.
    pub section: AccountSection,
    /// JSON payload of fields to update for the selected section.
    pub payload: Value,
}

/// Action for `cwng_manage_kobo_sync_token` (`/api/v1/account/kobo-sync-token`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum KoboTokenAction {
    /// Fetch the current Kobo sync token status/endpoint.
    Get,
    /// Generate or rotate the Kobo sync token (or trigger full sync when payload specifies it).
    Generate,
    /// Revoke/delete the current Kobo sync token.
    Revoke,
}

/// Parameters for `cwng_manage_kobo_sync_token`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct KoboSyncTokenParams {
    /// Action to perform: `get`, `generate`, or `revoke`.
    pub action: KoboTokenAction,
    /// Optional JSON payload for `generate` (e.g. `{}` or sync options).
    pub payload: Option<Value>,
}

/// HTTP method enum for generic scoped CWNG device/admin API helpers.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    fn into_reqwest(self) -> Method {
        match self {
            Self::Get => Method::GET,
            Self::Post => Method::POST,
            Self::Put => Method::PUT,
            Self::Patch => Method::PATCH,
            Self::Delete => Method::DELETE,
        }
    }
}

/// Parameters for `cwng_koreader_devices` (`/api/v1/devices/koreader[/*]`).
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct KoreaderDevicesParams {
    /// HTTP method (`GET`, `POST`, `PUT`, `PATCH`, `DELETE`). Defaults to `GET`.
    pub method: Option<HttpMethod>,
    /// Optional subpath under `/api/v1/devices/koreader/` (omit to target `/api/v1/devices/koreader`).
    pub subpath: Option<String>,
    /// Optional query parameters object.
    pub query: Option<Map<String, Value>>,
    /// Optional JSON request body.
    pub body: Option<Value>,
}

/// Action for `cwng_device_sleep_screen` (`/api/v1/devices/<public_id>/sleep-screen`).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SleepScreenAction {
    Get,
    Set,
    Delete,
}

/// Parameters for `cwng_device_sleep_screen`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeviceSleepScreenParams {
    /// Registered e-reader device public ID.
    pub public_id: String,
    /// Action to perform: `get`, `set`, or `delete`.
    pub action: SleepScreenAction,
    /// Optional JSON payload when `action` is `set`.
    pub payload: Option<Value>,
}

/// Parameters for `cwng_admin_request` (`/api/v1/admin/<subpath>`).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AdminRequestParams {
    /// HTTP method (`GET`, `POST`, `PUT`, `PATCH`, `DELETE`).
    pub method: HttpMethod,
    /// Path relative to `/api/v1/admin/` (e.g. `users`, `users/2`, `config`, `mail`, `security`, `fonts`, `value-maps`).
    pub subpath: String,
    /// Optional query parameters object.
    pub query: Option<Map<String, Value>>,
    /// Optional JSON request body.
    pub body: Option<Value>,
}

#[tool_router(router = cwng_admin_router, vis = "pub(crate)")]
impl CalibreMcpServer {
    /// Lists background tasks (own tasks for regular users, all tasks for admins).
    #[tool(
        name = "cwng_list_tasks",
        description = "List background tasks and their statuses in Calibre-Web-NextGen (conversions, uploads, email sends, duplicate scans)"
    )]
    pub async fn cwng_list_tasks(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/tasks").await)
    }

    /// Cancels a running or queued background task.
    #[tool(
        name = "cwng_cancel_task",
        description = "Cancel a running or queued background task in Calibre-Web-NextGen by task ID"
    )]
    pub async fn cwng_cancel_task(
        &self,
        Parameters(TaskIdParams { task_id }): Parameters<TaskIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let id = match validate_path_segment("task_id", &task_id) {
            Ok(id) => id,
            Err(err) => return err,
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/tasks/{id}/cancel"))
                .await,
        )
    }

    /// Returns library statistics and server version info from `/api/v1/about`.
    #[tool(
        name = "cwng_get_library_stats",
        description = "Get Calibre-Web-NextGen library counts (books, authors, categories/tags, series) and runtime/version information"
    )]
    pub async fn cwng_get_library_stats(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/about").await)
    }

    /// Lists detected duplicate book groups.
    #[tool(
        name = "cwng_list_duplicates",
        description = "List detected duplicate book groups in Calibre-Web-NextGen"
    )]
    pub async fn cwng_list_duplicates(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/duplicates").await)
    }

    /// Triggers a background duplicate book scan.
    #[tool(
        name = "cwng_trigger_duplicate_scan",
        description = "Trigger a background duplicate book scan in Calibre-Web-NextGen"
    )]
    pub async fn cwng_trigger_duplicate_scan(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.post_empty_or_ok("/api/v1/duplicates/scan").await)
    }

    /// Lists active notices/banners for the current user.
    #[tool(
        name = "cwng_list_notices",
        description = "List active user notices and banners in Calibre-Web-NextGen"
    )]
    pub async fn cwng_list_notices(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/notices").await)
    }

    /// Dismisses a user notice/banner by ID.
    #[tool(
        name = "cwng_dismiss_notice",
        description = "Dismiss a user notice/banner in Calibre-Web-NextGen by notice ID"
    )]
    pub async fn cwng_dismiss_notice(
        &self,
        Parameters(NoticeIdParams { notice_id }): Parameters<NoticeIdParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_empty_or_ok(&format!("/api/v1/notices/{notice_id}/dismiss"))
                .await,
        )
    }

    /// Lists upcoming scheduled CWA jobs (admin).
    #[tool(
        name = "cwng_list_scheduled_jobs",
        description = "List upcoming scheduled Calibre-Web-Automated / NextGen background jobs (admin)"
    )]
    pub async fn cwng_list_scheduled_jobs(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/cwa-scheduled/upcoming").await)
    }

    /// Exports CWA enforcement/import/conversion stats as CSV (admin).
    #[tool(
        name = "cwng_export_cwa_stats_csv",
        description = "Export Calibre-Web-Automated / NextGen statistics as CSV for a given tab_name (admin)"
    )]
    pub async fn cwng_export_cwa_stats_csv(
        &self,
        Parameters(ExportCwaStatsCsvParams {
            tab_name,
            output_path,
        }): Parameters<ExportCwaStatsCsvParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let tab = match validate_path_segment("tab_name", &tab_name) {
            Ok(t) => t,
            Err(err) => return err,
        };
        let file = match client
            .download_bytes(&format!("/cwa-stats-export-csv/{tab}"))
            .await
        {
            Ok(f) => f,
            Err(err) => return client_error_result(err),
        };

        let size_bytes = file.bytes.len();
        let mut response = Map::new();
        response.insert("tab_name".to_string(), json!(tab));
        response.insert("size_bytes".to_string(), json!(size_bytes));
        response.insert("content_type".to_string(), json!(file.content_type));
        response.insert("filename".to_string(), json!(file.filename));

        if let Some(ref dest) = output_path {
            let trimmed = dest.trim();
            if trimmed.is_empty() {
                return validation_error_result("output_path must not be empty");
            }
            if let Err(err) = write_local_file(trimmed.to_owned(), file.bytes.to_vec()).await {
                return validation_error_result(format!(
                    "failed to write CSV export to `{trimmed}`: {err}"
                ));
            }
            response.insert("saved_to".to_string(), json!(trimmed));
            return json_result(&Value::Object(response));
        }

        if size_bytes > MAX_INLINE_TEXT_EXPORT_BYTES {
            response.insert("truncated".to_string(), json!(true));
            response.insert(
                "preview".to_string(),
                json!(String::from_utf8_lossy(&file.bytes[..4096]).into_owned()),
            );
        } else {
            response.insert(
                "csv".to_string(),
                json!(String::from_utf8_lossy(&file.bytes).into_owned()),
            );
        }
        json_result(&Value::Object(response))
    }

    /// Returns the authenticated user profile, roles, and enabled features.
    #[tool(
        name = "cwng_get_current_user",
        description = "Get the currently authenticated Calibre-Web-NextGen user profile, permissions, and enabled instance features"
    )]
    pub async fn cwng_get_current_user(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.me().await)
    }

    /// Returns public instance authentication configuration.
    #[tool(
        name = "cwng_get_auth_config",
        description = "Get public Calibre-Web-NextGen authentication and instance configuration (instance_name, mail_configured, oauth_providers, registration)"
    )]
    pub async fn cwng_get_auth_config(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/auth/config").await)
    }

    /// Returns the current user's account settings snapshot.
    #[tool(
        name = "cwng_get_account",
        description = "Get the current user's account settings, preferences, and app passwords in Calibre-Web-NextGen"
    )]
    pub async fn cwng_get_account(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/account").await)
    }

    /// Updates a specific section of the current user's account settings.
    #[tool(
        name = "cwng_update_account",
        description = "Update a section of the current user's Calibre-Web-NextGen account (profile, password, preferences, sidebar, library-mode, app-passwords)"
    )]
    pub async fn cwng_update_account(
        &self,
        Parameters(UpdateAccountParams { section, payload }): Parameters<UpdateAccountParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(
            client
                .post_json_or_ok(&format!("/api/v1/account/{}", section.as_str()), &payload)
                .await,
        )
    }

    /// Manages the current user's Kobo sync token (get, generate/rotate, or revoke).
    #[tool(
        name = "cwng_manage_kobo_sync_token",
        description = "Get, generate/rotate, or revoke the current user's Kobo sync token in Calibre-Web-NextGen"
    )]
    pub async fn cwng_manage_kobo_sync_token(
        &self,
        Parameters(KoboSyncTokenParams { action, payload }): Parameters<KoboSyncTokenParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = "/api/v1/account/kobo-sync-token";
        match action {
            KoboTokenAction::Get => into_tool_result(client.get_json(path).await),
            KoboTokenAction::Generate => {
                let body = payload.unwrap_or_else(|| json!({}));
                into_tool_result(client.post_json_or_ok(path, &body).await)
            }
            KoboTokenAction::Revoke => into_tool_result(client.delete_or_ok(path).await),
        }
    }

    /// Interacts with KOReader device endpoints under `/api/v1/devices/koreader`.
    #[tool(
        name = "cwng_koreader_devices",
        description = "List or manage KOReader devices and sync endpoints under /api/v1/devices/koreader in Calibre-Web-NextGen"
    )]
    pub async fn cwng_koreader_devices(
        &self,
        Parameters(KoreaderDevicesParams {
            method,
            subpath,
            query,
            body,
        }): Parameters<KoreaderDevicesParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let path = match subpath {
            Some(ref sub) if !sub.trim().is_empty() => match validate_subpath("subpath", sub) {
                Ok(clean) => format!("/api/v1/devices/koreader/{clean}"),
                Err(err) => return err,
            },
            _ => "/api/v1/devices/koreader".to_string(),
        };
        let http_method = method.unwrap_or(HttpMethod::Get).into_reqwest();
        into_tool_result(
            client
                .request_json_or_ok(http_method, &path, query.as_ref(), body.as_ref())
                .await,
        )
    }

    /// Gets, sets, or deletes a registered e-reader device's sleep screen.
    #[tool(
        name = "cwng_device_sleep_screen",
        description = "Get, update, or delete a registered e-reader device's sleep screen in Calibre-Web-NextGen"
    )]
    pub async fn cwng_device_sleep_screen(
        &self,
        Parameters(DeviceSleepScreenParams {
            public_id,
            action,
            payload,
        }): Parameters<DeviceSleepScreenParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let device = match validate_path_segment("public_id", &public_id) {
            Ok(d) => d,
            Err(err) => return err,
        };
        let path = format!("/api/v1/devices/{device}/sleep-screen");
        match action {
            SleepScreenAction::Get => into_tool_result(client.get_json(&path).await),
            SleepScreenAction::Set => {
                let body = payload.unwrap_or_else(|| json!({}));
                into_tool_result(client.post_json_or_ok(&path, &body).await)
            }
            SleepScreenAction::Delete => into_tool_result(client.delete_or_ok(&path).await),
        }
    }

    /// Lists all users in Calibre-Web-NextGen (admin).
    #[tool(
        name = "cwng_admin_list_users",
        description = "List all Calibre-Web-NextGen user accounts (admin only)"
    )]
    pub async fn cwng_admin_list_users(&self) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        into_tool_result(client.get_json("/api/v1/admin/users").await)
    }

    /// Calls any admin endpoint strictly scoped under `/api/v1/admin/<subpath>`.
    #[tool(
        name = "cwng_admin_request",
        description = "Call a Calibre-Web-NextGen admin API endpoint strictly under /api/v1/admin/<subpath> (users CRUD, server config, mail, security, reader fonts, value maps, acquisition connections/jobs, cover flags, ingest folder labels)"
    )]
    pub async fn cwng_admin_request(
        &self,
        Parameters(AdminRequestParams {
            method,
            subpath,
            query,
            body,
        }): Parameters<AdminRequestParams>,
    ) -> CallToolResult {
        let client = match self.cwng() {
            Ok(c) => c,
            Err(err) => return client_error_result(err),
        };
        let clean = match validate_subpath("subpath", &subpath) {
            Ok(s) => s,
            Err(err) => return err,
        };
        let path = format!("/api/v1/admin/{clean}");
        into_tool_result(
            client
                .request_json_or_ok(method.into_reqwest(), &path, query.as_ref(), body.as_ref())
                .await,
        )
    }
}
