use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use axum::{
    Json, Router,
    extract::{Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    routing::{delete, get, post, put},
};
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
};
use serde_json::{Value, json};

use calibre_web_next_mcp::{
    clients::{ShelfmarkClient, ShelfmarkConfig},
    server::CalibreMcpServer,
    tools::shelfmark::{
        BookDownloadIdParams, CreateRequestParams, DismissActivityParams, GetBookMetadataParams,
        GetHistoryParams, GetReleaseRecordParams, GetSettingsParams, InspectReleaseParams,
        ListRequestsParams, LocalDownloadParams, ManageRequestParams, MetadataFieldOptionsParams,
        QueueDownloadParams, ReorderQueueParams, RequestAction, SearchBooksParams,
        SearchReleasesParams, SetQueuePriorityParams, UpdateSettingsParams,
    },
};

const TEST_API_KEY: &str = "sm-test-api-key";

async fn spawn_mock_server(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve mock");
    });
    format!("http://{addr}")
}

fn check_api_key(headers: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
    let bearer_ok = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        == Some(&format!("Bearer {TEST_API_KEY}"));
    let x_api_key_ok = headers.get("X-Api-Key").and_then(|v| v.to_str().ok()) == Some(TEST_API_KEY);
    if bearer_ok && x_api_key_ok {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "missing or invalid API key" })),
        ))
    }
}

fn build_shelfmark_mock() -> Router {
    Router::new()
        .route(
            "/api/health",
            get(|| async { Json(json!({ "status": "ok", "version": "1.2.3" })) }),
        )
        .route(
            "/api/config",
            get(|| async {
                Json(json!({
                    "auth_mode": "api_key",
                    "content_types": ["ebook", "audiobook"],
                    "providers": ["hardcover", "openlibrary"]
                }))
            }),
        )
        .route(
            "/api/stats",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "books_added_7d": { "epub": 4 },
                        "queue_counts": { "queued": 1, "downloading": 1 },
                        "failures_7d": 0
                    })),
                )
            }),
        )
        .route(
            "/api/metadata/providers",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "providers": ["hardcover", "openlibrary"] })),
                )
            }),
        )
        .route(
            "/api/metadata/config",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "active_provider": "hardcover", "fields": ["author", "isbn"] })),
                )
            }),
        )
        .route(
            "/api/metadata/field-options",
            get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "provider": params.get("provider"),
                            "field": params.get("field"),
                            "options": ["en", "fr"]
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/metadata/search",
            get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "books": [{
                                "provider": params.get("provider").cloned().unwrap_or_else(|| "hardcover".to_owned()),
                                "provider_id": "hc-42",
                                "title": "Dune",
                                "authors": ["Frank Herbert"]
                            }],
                            "echo_query": params,
                            "page": 1,
                            "has_more": false
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/metadata/book/{provider}/{book_id}",
            get(
                |headers: HeaderMap, Path((provider, book_id)): Path<(String, String)>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "provider": provider,
                            "provider_id": book_id,
                            "title": "Dune",
                            "isbn": "9780441172719"
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/release-sources",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "sources": ["direct_download", "prowlarr"] })),
                )
            }),
        )
        .route(
            "/api/release-sources/{source_name}/records/{*record_id}",
            get(
                |headers: HeaderMap, Path((source_name, record_id)): Path<(String, String)>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "source": source_name, "record_id": record_id })),
                    )
                },
            ),
        )
        .route(
            "/api/releases",
            get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "releases": [{
                                "source": params.get("source").cloned().unwrap_or_else(|| "direct_download".to_owned()),
                                "source_id": "rel-99",
                                "title": "Dune (EPUB)",
                                "format": "epub",
                                "size": "2.4 MB"
                            }],
                            "echo_query": params
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/releases/inspect",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "inspected": true, "source_id": body["source_id"] })),
                )
            }),
        )
        .route(
            "/api/releases/download",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "status": "queued",
                        "priority": body.get("priority").cloned().unwrap_or(json!(0)),
                        "received": body
                    })),
                )
            }),
        )
        .route(
            "/api/status",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "queued": { "direct/abc-1": { "title": "Dune" } },
                        "downloading": {},
                        "complete": { "done-1": { "title": "Foundation" } },
                        "error": {}
                    })),
                )
            }),
        )
        .route(
            "/api/downloads/active",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "active": [{ "id": "direct/abc-1", "progress": 55 }] })),
                )
            }),
        )
        .route(
            "/api/queue/order",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "order": [{ "id": "direct/abc-1", "priority": 10 }] })),
                )
            }),
        )
        .route(
            "/api/queue/{*rest}",
            put(|headers: HeaderMap, Path(rest): Path<String>, Json(body): Json<Value>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                let book_id = rest.strip_suffix("/priority").unwrap_or(&rest);
                (
                    StatusCode::OK,
                    Json(json!({ "book_id": book_id, "priority": body["priority"] })),
                )
            }),
        )
        .route(
            "/api/queue/reorder",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (StatusCode::OK, Json(json!({ "reordered": body["order"] })))
            }),
        )
        .route(
            "/api/download/{*rest}",
            delete(|headers: HeaderMap, Path(rest): Path<String>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                let book_id = rest.strip_suffix("/cancel").unwrap_or(&rest);
                (
                    StatusCode::OK,
                    Json(json!({ "cancelled": true, "book_id": book_id })),
                )
            })
            .post(|headers: HeaderMap, Path(rest): Path<String>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                let book_id = rest.strip_suffix("/retry").unwrap_or(&rest);
                (
                    StatusCode::OK,
                    Json(json!({ "retried": true, "book_id": book_id })),
                )
            }),
        )
        .route(
            "/api/localdownload",
            get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    if let Err((status, body)) = check_api_key(&headers) {
                        return (status, HeaderMap::new(), body.to_string().into_bytes());
                    }
                    let id = params.get("id").cloned().unwrap_or_default();
                    let mut resp_headers = HeaderMap::new();
                    resp_headers.insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/epub+zip"),
                    );
                    resp_headers.insert(
                        header::CONTENT_DISPOSITION,
                        HeaderValue::from_str(&format!("attachment; filename=\"{id}.epub\""))
                            .unwrap(),
                    );
                    (StatusCode::OK, resp_headers, b"FAKE-EPUB-BYTES".to_vec())
                },
            ),
        )
        .route(
            "/api/activity/snapshot",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "active": [], "recent": ["done-1"], "requests": [] })),
                )
            }),
        )
        .route(
            "/api/activity/history",
            get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "items": [{ "id": "done-1", "status": "complete" }],
                            "echo_query": params
                        })),
                    )
                },
            )
            .delete(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (StatusCode::OK, Json(json!({ "cleared": true })))
            }),
        )
        .route(
            "/api/activity/dismiss",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (StatusCode::OK, Json(json!({ "dismissed": body })))
            }),
        )
        .route(
            "/api/activity/dismiss-many",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (StatusCode::OK, Json(json!({ "dismissed_many": body["items"] })))
            }),
        )
        .route(
            "/api/request-policy",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (StatusCode::OK, Json(json!({ "mode": "direct_download" })))
            }),
        )
        .route(
            "/api/requests",
            get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "scope": "user", "items": [], "echo_query": params })),
                    )
                },
            )
            .post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::CREATED,
                    Json(json!({ "id": 7, "created": body })),
                )
            }),
        )
        .route(
            "/api/requests/{request_id}",
            delete(|headers: HeaderMap, Path(request_id): Path<u64>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "cancelled_request_id": request_id })),
                )
            }),
        )
        .route(
            "/api/admin/requests",
            get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "scope": "admin", "items": [{ "id": 7 }], "echo_query": params })),
                    )
                },
            ),
        )
        .route(
            "/api/admin/requests/{request_id}/fulfil",
            post(|headers: HeaderMap, Path(request_id): Path<u64>, body: String| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                (
                    StatusCode::OK,
                    Json(json!({ "action": "fulfil", "request_id": request_id, "release": parsed })),
                )
            }),
        )
        .route(
            "/api/admin/requests/{request_id}/reject",
            post(
                |headers: HeaderMap, Path(request_id): Path<u64>, Json(body): Json<Value>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "action": "reject", "request_id": request_id, "note": body["note"] })),
                    )
                },
            ),
        )
        .route(
            "/api/admin/requests/{request_id}/reopen",
            post(|headers: HeaderMap, Path(request_id): Path<u64>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "action": "reopen", "request_id": request_id })),
                )
            }),
        )
        .route(
            "/api/settings",
            get(|headers: HeaderMap| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "tabs": ["general", "downloads"] })),
                )
            }),
        )
        .route(
            "/api/settings/{tab}",
            get(|headers: HeaderMap, Path(tab): Path<String>| async move {
                if let Err(err) = check_api_key(&headers) {
                    return err;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "tab": tab, "values": { "max_concurrent": 2 } })),
                )
            })
            .put(
                |headers: HeaderMap, Path(tab): Path<String>, Json(body): Json<Value>| async move {
                    if let Err(err) = check_api_key(&headers) {
                        return err;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "tab": tab, "updated": body })),
                    )
                },
            ),
        )
}

fn build_server(base_url: &str) -> CalibreMcpServer {
    let cfg = ShelfmarkConfig::new(
        base_url,
        Some(TEST_API_KEY.to_owned()),
        None,
        None,
        Duration::from_secs(5),
    )
    .expect("shelfmark config");
    let client = ShelfmarkClient::new(cfg).expect("shelfmark client");
    CalibreMcpServer::from_clients(None, Some(client))
}

fn extract_text(result: &CallToolResult) -> &str {
    match result.content.first() {
        Some(ContentBlock::Text(text)) => &text.text,
        other => panic!("expected text content block, got: {other:?}"),
    }
}

fn assert_ok_json(result: &CallToolResult) -> Value {
    assert_ne!(
        result.is_error,
        Some(true),
        "expected success result, got error: {}",
        extract_text(result)
    );
    serde_json::from_str(extract_text(result)).expect("valid JSON tool response")
}

fn assert_err_contains(result: &CallToolResult, needle: &str) {
    assert_eq!(result.is_error, Some(true), "expected tool error result");
    let text = extract_text(result);
    assert!(
        text.contains(needle),
        "expected error containing `{needle}`, got `{text}`"
    );
}

#[test]
fn shelfmark_tools_are_registered_with_descriptions_and_schemas() {
    let server = CalibreMcpServer::from_clients(None, None);
    let tools = server.list_tools();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();

    let expected = [
        "ping",
        "health",
        "shelfmark_health",
        "shelfmark_get_stats",
        "shelfmark_list_metadata_providers",
        "shelfmark_get_metadata_config",
        "shelfmark_get_metadata_field_options",
        "shelfmark_search_books",
        "shelfmark_get_book_metadata",
        "shelfmark_list_release_sources",
        "shelfmark_get_release_record",
        "shelfmark_search_releases",
        "shelfmark_inspect_release",
        "shelfmark_queue_download",
        "shelfmark_get_status",
        "shelfmark_list_active_downloads",
        "shelfmark_get_queue_order",
        "shelfmark_set_queue_priority",
        "shelfmark_reorder_queue",
        "shelfmark_cancel_download",
        "shelfmark_retry_download",
        "shelfmark_local_download",
        "shelfmark_get_activity",
        "shelfmark_get_history",
        "shelfmark_clear_history",
        "shelfmark_dismiss_activity",
        "shelfmark_get_request_policy",
        "shelfmark_list_requests",
        "shelfmark_create_request",
        "shelfmark_manage_request",
        "shelfmark_get_settings",
        "shelfmark_update_settings",
    ];

    for name in expected {
        let tool = tools
            .iter()
            .find(|t| t.name.as_ref() == name)
            .unwrap_or_else(|| panic!("missing registered tool `{name}` in {names:?}"));
        assert!(
            tool.description
                .as_deref()
                .is_some_and(|d| !d.trim().is_empty()),
            "tool `{name}` must have a non-empty description"
        );
    }
}

#[tokio::test]
async fn unconfigured_shelfmark_returns_helpful_error() {
    let server = CalibreMcpServer::from_clients(None, None);

    let res = server.shelfmark_health().await;
    assert_err_contains(&res, "SHELFMARK_URL");

    let res = server
        .shelfmark_search_books(Parameters(SearchBooksParams {
            query: "Dune".to_owned(),
            provider: None,
            content_type: None,
            limit: None,
            page: None,
            sort: None,
            extra_fields: None,
        }))
        .await;
    assert_err_contains(&res, "SHELFMARK_URL");

    let res = server.shelfmark_get_status().await;
    assert_err_contains(&res, "SHELFMARK_URL");
}

#[tokio::test]
async fn shelfmark_two_step_search_and_download_flow() {
    let base_url = spawn_mock_server(build_shelfmark_mock()).await;
    let server = build_server(&base_url);

    // Health + config + stats
    let health = assert_ok_json(&server.shelfmark_health().await);
    assert_eq!(health["healthy"], true);
    assert_eq!(health["auth_mode"], "api_key");
    assert_eq!(health["health"]["status"], "ok");
    assert_eq!(health["config"]["auth_mode"], "api_key");

    let stats = assert_ok_json(&server.shelfmark_get_stats().await);
    assert_eq!(stats["books_added_7d"]["epub"], 4);

    // Metadata providers, config, field options
    let providers = assert_ok_json(&server.shelfmark_list_metadata_providers().await);
    assert_eq!(providers["providers"][0], "hardcover");

    let meta_cfg = assert_ok_json(&server.shelfmark_get_metadata_config().await);
    assert_eq!(meta_cfg["active_provider"], "hardcover");

    let field_opts = assert_ok_json(
        &server
            .shelfmark_get_metadata_field_options(Parameters(MetadataFieldOptionsParams {
                provider: "hardcover".to_owned(),
                field: "language".to_owned(),
            }))
            .await,
    );
    assert_eq!(field_opts["field"], "language");

    // Step 1: Metadata search
    let mut extra = BTreeMap::new();
    extra.insert("author".to_owned(), "Frank Herbert".to_owned());
    let books = assert_ok_json(
        &server
            .shelfmark_search_books(Parameters(SearchBooksParams {
                query: "Dune".to_owned(),
                provider: Some("hardcover".to_owned()),
                content_type: Some("ebook".to_owned()),
                limit: Some(150), // clamped to 100
                page: Some(1),
                sort: Some("relevance".to_owned()),
                extra_fields: Some(extra),
            }))
            .await,
    );
    assert_eq!(books["books"][0]["provider_id"], "hc-42");
    assert_eq!(books["echo_query"]["limit"], "100");
    assert_eq!(books["echo_query"]["author"], "Frank Herbert");

    // Full book metadata lookup
    let book_meta = assert_ok_json(
        &server
            .shelfmark_get_book_metadata(Parameters(GetBookMetadataParams {
                provider: "hardcover".to_owned(),
                book_id: "hc-42".to_owned(),
            }))
            .await,
    );
    assert_eq!(book_meta["isbn"], "9780441172719");

    // Release sources & raw record
    let sources = assert_ok_json(&server.shelfmark_list_release_sources().await);
    assert_eq!(sources["sources"][0], "direct_download");

    let record = assert_ok_json(
        &server
            .shelfmark_get_release_record(Parameters(GetReleaseRecordParams {
                source_name: "direct_download".to_owned(),
                record_id: "md5/abc123".to_owned(),
            }))
            .await,
    );
    assert_eq!(record["record_id"], "md5/abc123");

    // Step 2: Release search (provider + book_id)
    let releases = assert_ok_json(
        &server
            .shelfmark_search_releases(Parameters(SearchReleasesParams {
                provider: Some("hardcover".to_owned()),
                book_id: Some("hc-42".to_owned()),
                source: Some("direct_download".to_owned()),
                content_type: Some("ebook".to_owned()),
                languages: Some(vec!["en".to_owned(), "fr".to_owned()]),
                manual_query: None,
                indexers: Some(vec!["mam".to_owned()]),
                expand_search: Some(true),
            }))
            .await,
    );
    assert_eq!(releases["releases"][0]["source_id"], "rel-99");
    assert_eq!(releases["echo_query"]["languages"], "en,fr");
    assert_eq!(releases["echo_query"]["expand_search"], "true");

    // Release search with manual_query only
    let manual = assert_ok_json(
        &server
            .shelfmark_search_releases(Parameters(SearchReleasesParams {
                provider: None,
                book_id: None,
                source: None,
                content_type: None,
                languages: None,
                manual_query: Some("Dune Frank Herbert".to_owned()),
                indexers: None,
                expand_search: None,
            }))
            .await,
    );
    assert_eq!(manual["echo_query"]["manual_query"], "Dune Frank Herbert");

    // Inspect release
    let inspected = assert_ok_json(
        &server
            .shelfmark_inspect_release(Parameters(InspectReleaseParams {
                release: releases["releases"][0].clone(),
            }))
            .await,
    );
    assert_eq!(inspected["inspected"], true);
    assert_eq!(inspected["source_id"], "rel-99");

    // Queue download
    let queued = assert_ok_json(
        &server
            .shelfmark_queue_download(Parameters(QueueDownloadParams {
                source: "direct_download".to_owned(),
                source_id: "rel-99".to_owned(),
                title: "Dune (EPUB)".to_owned(),
                format: Some("epub".to_owned()),
                size: Some("2.4 MB".to_owned()),
                content_type: Some("ebook".to_owned()),
                priority: Some(5),
                extra: Some(json!({ "md5": "abc123" })),
                request_id: None,
                on_behalf_of_user_id: None,
            }))
            .await,
    );
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["priority"], 5);
    assert_eq!(queued["received"]["source_id"], "rel-99");
}

#[tokio::test]
async fn shelfmark_queue_status_cancel_retry_and_local_download() {
    let base_url = spawn_mock_server(build_shelfmark_mock()).await;
    let server = build_server(&base_url);

    let status = assert_ok_json(&server.shelfmark_get_status().await);
    assert_eq!(status["queued"]["direct/abc-1"]["title"], "Dune");

    let active = assert_ok_json(&server.shelfmark_list_active_downloads().await);
    assert_eq!(active["active"][0]["progress"], 55);

    let order = assert_ok_json(&server.shelfmark_get_queue_order().await);
    assert_eq!(order["order"][0]["id"], "direct/abc-1");

    let prio = assert_ok_json(
        &server
            .shelfmark_set_queue_priority(Parameters(SetQueuePriorityParams {
                book_id: "direct/abc-1".to_owned(),
                priority: 20,
            }))
            .await,
    );
    assert_eq!(prio["book_id"], "direct/abc-1");
    assert_eq!(prio["priority"], 20);

    let reordered = assert_ok_json(
        &server
            .shelfmark_reorder_queue(Parameters(ReorderQueueParams {
                order: vec!["direct/abc-2".to_owned(), "direct/abc-1".to_owned()],
            }))
            .await,
    );
    assert_eq!(reordered["reordered"][0], "direct/abc-2");

    let cancelled = assert_ok_json(
        &server
            .shelfmark_cancel_download(Parameters(BookDownloadIdParams {
                book_id: "direct/abc-1".to_owned(),
            }))
            .await,
    );
    assert_eq!(cancelled["cancelled"], true);
    assert_eq!(cancelled["book_id"], "direct/abc-1");

    let retried = assert_ok_json(
        &server
            .shelfmark_retry_download(Parameters(BookDownloadIdParams {
                book_id: "direct/abc-1".to_owned(),
            }))
            .await,
    );
    assert_eq!(retried["retried"], true);
    assert_eq!(retried["book_id"], "direct/abc-1");

    // Local download (metadata-only)
    let meta_only = assert_ok_json(
        &server
            .shelfmark_local_download(Parameters(LocalDownloadParams {
                id: "done-1".to_owned(),
                output_path: None,
            }))
            .await,
    );
    assert_eq!(meta_only["filename"], "done-1.epub");
    assert_eq!(meta_only["size_bytes"], 15);
    assert!(meta_only.get("saved_to").is_none());

    // Local download (saving to file)
    let tmp_path = std::env::temp_dir().join(format!("shelfmark-test-{}.epub", std::process::id()));
    let saved = assert_ok_json(
        &server
            .shelfmark_local_download(Parameters(LocalDownloadParams {
                id: "done-1".to_owned(),
                output_path: Some(tmp_path.to_string_lossy().into_owned()),
            }))
            .await,
    );
    assert_eq!(saved["saved_to"], tmp_path.to_string_lossy().as_ref());
    let disk_bytes = std::fs::read(&tmp_path).expect("read saved file");
    assert_eq!(disk_bytes, b"FAKE-EPUB-BYTES");
    let _ = std::fs::remove_file(&tmp_path);
}

#[tokio::test]
async fn shelfmark_activity_history_requests_and_settings() {
    let base_url = spawn_mock_server(build_shelfmark_mock()).await;
    let server = build_server(&base_url);

    // Activity & history
    let activity = assert_ok_json(&server.shelfmark_get_activity().await);
    assert_eq!(activity["recent"][0], "done-1");

    let history = assert_ok_json(
        &server
            .shelfmark_get_history(Parameters(GetHistoryParams {
                limit: Some(10),
                offset: Some(0),
                status: Some("complete".to_owned()),
                search: Some("Foundation".to_owned()),
            }))
            .await,
    );
    assert_eq!(history["items"][0]["id"], "done-1");
    assert_eq!(history["echo_query"]["status"], "complete");

    let cleared = assert_ok_json(&server.shelfmark_clear_history().await);
    assert_eq!(cleared["cleared"], true);

    let dismissed_one = assert_ok_json(
        &server
            .shelfmark_dismiss_activity(Parameters(DismissActivityParams {
                item_type: Some("download".to_owned()),
                item_key: Some("done-1".to_owned()),
                items: None,
            }))
            .await,
    );
    assert_eq!(dismissed_one["dismissed"]["item_key"], "done-1");

    let dismissed_many = assert_ok_json(
        &server
            .shelfmark_dismiss_activity(Parameters(DismissActivityParams {
                item_type: None,
                item_key: None,
                items: Some(vec![
                    json!({ "item_type": "download", "item_key": "a" }),
                    json!({ "item_type": "download", "item_key": "b" }),
                ]),
            }))
            .await,
    );
    assert_eq!(dismissed_many["dismissed_many"][1]["item_key"], "b");

    // Request policy & workflow
    let policy = assert_ok_json(&server.shelfmark_get_request_policy().await);
    assert_eq!(policy["mode"], "direct_download");

    let user_reqs = assert_ok_json(
        &server
            .shelfmark_list_requests(Parameters(ListRequestsParams {
                admin: Some(false),
                status: Some("pending".to_owned()),
                limit: Some(20),
                offset: None,
            }))
            .await,
    );
    assert_eq!(user_reqs["scope"], "user");

    let admin_reqs = assert_ok_json(
        &server
            .shelfmark_list_requests(Parameters(ListRequestsParams {
                admin: Some(true),
                status: None,
                limit: None,
                offset: None,
            }))
            .await,
    );
    assert_eq!(admin_reqs["scope"], "admin");

    let created = assert_ok_json(
        &server
            .shelfmark_create_request(Parameters(CreateRequestParams {
                request: json!({ "provider": "hardcover", "book_id": "hc-42" }),
            }))
            .await,
    );
    assert_eq!(created["id"], 7);

    let fulfilled = assert_ok_json(
        &server
            .shelfmark_manage_request(Parameters(ManageRequestParams {
                request_id: 7,
                action: RequestAction::Fulfil,
                note: None,
                release: Some(json!({ "source": "direct_download", "source_id": "rel-99" })),
            }))
            .await,
    );
    assert_eq!(fulfilled["action"], "fulfil");
    assert_eq!(fulfilled["release"]["source_id"], "rel-99");

    let rejected = assert_ok_json(
        &server
            .shelfmark_manage_request(Parameters(ManageRequestParams {
                request_id: 7,
                action: RequestAction::Reject,
                note: Some("Already in library".to_owned()),
                release: None,
            }))
            .await,
    );
    assert_eq!(rejected["action"], "reject");
    assert_eq!(rejected["note"], "Already in library");

    let reopened = assert_ok_json(
        &server
            .shelfmark_manage_request(Parameters(ManageRequestParams {
                request_id: 7,
                action: RequestAction::Reopen,
                note: None,
                release: None,
            }))
            .await,
    );
    assert_eq!(reopened["action"], "reopen");

    let cancelled_req = assert_ok_json(
        &server
            .shelfmark_manage_request(Parameters(ManageRequestParams {
                request_id: 7,
                action: RequestAction::Cancel,
                note: None,
                release: None,
            }))
            .await,
    );
    assert_eq!(cancelled_req["cancelled_request_id"], 7);

    // Settings
    let all_settings = assert_ok_json(
        &server
            .shelfmark_get_settings(Parameters(GetSettingsParams { tab: None }))
            .await,
    );
    assert_eq!(all_settings["tabs"][0], "general");

    let tab_settings = assert_ok_json(
        &server
            .shelfmark_get_settings(Parameters(GetSettingsParams {
                tab: Some("downloads".to_owned()),
            }))
            .await,
    );
    assert_eq!(tab_settings["tab"], "downloads");

    let mut updates = BTreeMap::new();
    updates.insert("max_concurrent".to_owned(), json!(4));
    let updated = assert_ok_json(
        &server
            .shelfmark_update_settings(Parameters(UpdateSettingsParams {
                tab: "downloads".to_owned(),
                values: updates,
            }))
            .await,
    );
    assert_eq!(updated["updated"]["max_concurrent"], 4);
}

#[tokio::test]
async fn shelfmark_tools_validate_inputs_and_reject_path_traversal() {
    let base_url = spawn_mock_server(build_shelfmark_mock()).await;
    let server = build_server(&base_url);

    // Missing both provider+book_id and manual_query
    let res = server
        .shelfmark_search_releases(Parameters(SearchReleasesParams {
            provider: Some("hardcover".to_owned()),
            book_id: None,
            source: None,
            content_type: None,
            languages: None,
            manual_query: None,
            indexers: None,
            expand_search: None,
        }))
        .await;
    assert_err_contains(&res, "manual_query");

    // Path traversal in book_id
    let res = server
        .shelfmark_cancel_download(Parameters(BookDownloadIdParams {
            book_id: "../admin/users".to_owned(),
        }))
        .await;
    assert_err_contains(&res, "invalid path segment");

    // Path traversal in settings tab
    let res = server
        .shelfmark_get_settings(Parameters(GetSettingsParams {
            tab: Some("../stats".to_owned()),
        }))
        .await;
    assert_err_contains(&res, "invalid path characters");

    // Empty query
    let res = server
        .shelfmark_search_books(Parameters(SearchBooksParams {
            query: "   ".to_owned(),
            provider: None,
            content_type: None,
            limit: None,
            page: None,
            sort: None,
            extra_fields: None,
        }))
        .await;
    assert_err_contains(&res, "non-empty");
}
