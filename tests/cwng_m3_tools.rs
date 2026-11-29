use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    routing::{delete, get, patch, post, put},
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
};
use serde_json::{Map, Value, json};
use tokio::sync::RwLock;

use calibre_web_next_mcp::{
    clients::{CwngClient, CwngConfig},
    server::CalibreMcpServer,
    tools::{
        cwng_admin::{
            AccountSection, AdminRequestParams, DeviceSleepScreenParams, ExportCwaStatsCsvParams,
            HttpMethod, KoboSyncTokenParams, KoboTokenAction, KoreaderDevicesParams,
            NoticeIdParams, SleepScreenAction, TaskIdParams, UpdateAccountParams,
        },
        cwng_catalog::BookIdParams,
        cwng_files::{
            AddBookFormatParams, AnnotationExportFormat, BatchMyLibraryParams, BookExportFormat,
            CreateAnnotationParams, CustomColumnBooksParams, CustomColumnIdParams,
            DeleteAnnotationParams, DownloadBookParams, ExportAnnotationsParams, ExportBooksParams,
            MyLibraryBatchAction, MyLibraryMembershipParams, MyLibrarySingleAction,
            PreviewMagicShelfParams, ReorderShelfParams, SetBookBookmarkParams,
            SetMagicShelfKoboSyncParams, SetMagicShelfVisibilityParams, ShelfAvailableBooksParams,
            ShelfSeriesParams, UpdateAnnotationParams, UploadBookParams,
        },
        cwng_metadata::{
            BookIdentifier, ConvertBookParams, DeleteBookFormatParams, MetadataListMode,
            MetadataTypeaheadParams, QueueDeviceDeliveryParams, RenameTagParams,
            SearchExternalMetadataParams, SendToEreaderParams, SetBookCoverParams, TagIdParams,
            TypeaheadField, UpdateBookMetadataParams,
        },
        cwng_organization::ShelfIdParams,
    },
};

const FAKE_EPUB: &[u8] = b"PK\x03\x04fake-epub-payload-bytes";
const FAKE_JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46];

#[derive(Clone, Default)]
struct MockState {
    session: Arc<RwLock<String>>,
    csrf: Arc<RwLock<String>>,
}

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

fn check_session(
    state: &MockState,
    headers: &HeaderMap,
    require_csrf: bool,
) -> Result<(), StatusCode> {
    let expected_sess = state
        .session
        .try_read()
        .map(|s| s.clone())
        .unwrap_or_default();
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if expected_sess.is_empty() || !cookie.contains(&expected_sess) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if require_csrf {
        let expected_csrf = state.csrf.try_read().map(|s| s.clone()).unwrap_or_default();
        let got_csrf = headers
            .get("X-CSRFToken")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if expected_csrf.is_empty() || got_csrf != expected_csrf {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(())
}

fn extract_json(result: CallToolResult) -> Value {
    assert_ne!(
        result.is_error,
        Some(true),
        "expected success result, got error: {:?}",
        result.content
    );
    let text = match result.content.first() {
        Some(ContentBlock::Text(t)) => t.text.as_str(),
        other => panic!("expected text content, got {other:?}"),
    };
    serde_json::from_str(text).expect("valid JSON tool output")
}

fn extract_error_text(result: CallToolResult) -> String {
    assert_eq!(
        result.is_error,
        Some(true),
        "expected error result, got success: {:?}",
        result.content
    );
    match result.content.first() {
        Some(ContentBlock::Text(t)) => t.text.clone(),
        other => panic!("expected text error content, got {other:?}"),
    }
}

fn make_server(base_url: &str) -> CalibreMcpServer {
    let cfg = CwngConfig::new(
        base_url,
        Some("alice".to_string()),
        Some("secret".to_string()),
        false,
        Duration::from_secs(5),
    )
    .expect("cwng config");
    let client = CwngClient::new(cfg).expect("cwng client");
    CalibreMcpServer::from_clients(Some(client), None)
}

fn build_cwng_m3_mock(state: MockState) -> Router {
    Router::new()
        .route(
            "/api/v1/auth/csrf",
            get(|State(st): State<MockState>| async move {
                *st.csrf.write().await = "csrf-m3".to_string();
                let mut headers = HeaderMap::new();
                headers.insert(
                    header::SET_COOKIE,
                    HeaderValue::from_static("session=pre-auth; Path=/"),
                );
                (headers, Json(json!({ "csrf_token": "csrf-m3" })))
            }),
        )
        .route(
            "/api/v1/auth/login",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    let got_csrf = headers
                        .get("X-CSRFToken")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    if got_csrf != "csrf-m3" || body["username"] != "alice" {
                        return (
                            StatusCode::UNAUTHORIZED,
                            HeaderMap::new(),
                            Json(json!({ "error": "unauthorized" })),
                        );
                    }
                    *st.session.write().await = "sess-m3".to_string();
                    let mut resp_headers = HeaderMap::new();
                    resp_headers.insert(
                        header::SET_COOKIE,
                        HeaderValue::from_static("session=sess-m3; Path=/"),
                    );
                    (
                        StatusCode::OK,
                        resp_headers,
                        Json(json!({ "username": "alice", "id": 1 })),
                    )
                },
            ),
        )
        // --- Issue #6: Metadata, Covers, Conversion, Deletion, E-Reader, Tags ---
        .route(
            "/api/v1/books/{id}/metadata",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "id": id, "title": "Dune", "tags": ["Sci-Fi"] })),
                    )
                },
            )
            .post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "id": id, "updated": body })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/metadata/typeahead/{field}",
            get(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(field): Path<String>,
                 Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "field": field,
                            "q": params.get("q"),
                            "suggestions": ["Sci-Fi", "Science"]
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/isbn-candidates",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "candidates": ["9780441172719"] })),
                    )
                },
            ),
        )
        .route(
            "/metadata/provider",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (
                    StatusCode::OK,
                    Json(json!([{ "id": "google", "name": "Google Books", "active": true }])),
                )
            }),
        )
        .route(
            "/metadata/search",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "results": [{ "title": "Dune", "source": "google" }],
                            "query": body["query"],
                            "locale": body["locale"],
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/cover",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 body: Bytes| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    let ct = headers
                        .get(header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    if ct.contains("multipart/form-data") {
                        let text = String::from_utf8_lossy(&body);
                        let has_file = text.contains("name=\"file\"");
                        (
                            StatusCode::OK,
                            Json(json!({ "book_id": id, "mode": "upload", "has_file": has_file })),
                        )
                    } else {
                        let parsed: Value = serde_json::from_slice(&body).unwrap_or_default();
                        (
                            StatusCode::OK,
                            Json(json!({ "book_id": id, "mode": "url", "url": parsed["url"] })),
                        )
                    }
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/convert",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "ok": true,
                            "book_id": id,
                            "from": body["from"],
                            "to": body["to"],
                            "task_id": "conv-123"
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/delete",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "deleted": true, "id": id })))
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/formats/{fmt}/delete",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path((id, fmt)): Path<(i64, String)>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "deleted": true, "id": id, "format": fmt })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/send",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "ok": true, "book_id": id, "request": body })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/send-recipients",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (
                    StatusCode::OK,
                    Json(json!({ "others": [{ "id": 2, "name": "bob", "emails": "bob@kindle.com" }] })),
                )
            }),
        )
        .route(
            "/api/v1/books/{id}/device-deliveries",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "queued": true, "book_id": id, "device": body["device"] })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/tags/{id}",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "id": id, "name": body["name"], "merged": body["merge"] })),
                    )
                },
            )
            .delete(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "id": id, "deleted": true })))
                },
            ),
        )
        // --- Issue #7: Upload, Download, Export, Annotations, Columns, Personal Library, Shelves ---
        .route(
            "/api/v1/upload",
            post(
                |State(st): State<MockState>, headers: HeaderMap, body: Bytes| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    let text = String::from_utf8_lossy(&body);
                    let has_file = text.contains("name=\"file\"");
                    (
                        StatusCode::OK,
                        Json(json!({ "queued": ["uploaded.epub"], "errors": [], "has_file": has_file })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/formats",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 body: Bytes| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    let text = String::from_utf8_lossy(&body);
                    let has_file = text.contains("name=\"file\"");
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "queued": true, "has_file": has_file })),
                    )
                },
            ),
        )
        .route(
            "/download/{id}/{fmt}",
            get(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path((id, fmt)): Path<(i64, String)>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, HeaderMap::new(), Bytes::new());
                    }
                    let mut resp_headers = HeaderMap::new();
                    resp_headers.insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/epub+zip"),
                    );
                    let disp = format!("attachment; filename=\"book-{id}.{}\"", fmt.to_lowercase());
                    resp_headers.insert(
                        header::CONTENT_DISPOSITION,
                        HeaderValue::from_str(&disp).unwrap(),
                    );
                    (StatusCode::OK, resp_headers, Bytes::from_static(FAKE_EPUB))
                },
            ),
        )
        .route(
            "/api/v1/books/export",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, HeaderMap::new(), Bytes::new());
                    }
                    let mut resp_headers = HeaderMap::new();
                    resp_headers.insert("X-Export-Count", HeaderValue::from_static("2"));
                    if body["format"] == "json" {
                        resp_headers.insert(
                            header::CONTENT_TYPE,
                            HeaderValue::from_static("application/json"),
                        );
                        (
                            StatusCode::OK,
                            resp_headers,
                            Bytes::from_static(br#"[{"id":1,"title":"Dune"},{"id":2,"title":"Foundation"}]"#),
                        )
                    } else {
                        resp_headers.insert(
                            header::CONTENT_TYPE,
                            HeaderValue::from_static("text/csv; charset=utf-8"),
                        );
                        (
                            StatusCode::OK,
                            resp_headers,
                            Bytes::from_static(b"id,title\n1,Dune\n2,Foundation\n"),
                        )
                    }
                },
            ),
        )
        .route(
            "/annotations/{id}/data.json",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "annotations": [{ "id": "a1", "text": "Fear is the mind-killer" }] })),
                    )
                },
            ),
        )
        .route(
            "/annotations/{id}/export.md",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(_id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, HeaderMap::new(), String::new());
                    }
                    let mut h = HeaderMap::new();
                    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/markdown"));
                    (StatusCode::OK, h, "# Annotations\n- Fear is the mind-killer\n".to_string())
                },
            ),
        )
        .route(
            "/annotations/{id}/export.json",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "book_id": id, "format": "json" })))
                },
            ),
        )
        .route(
            "/annotations/{id}",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "id": "a2", "book_id": id, "data": body })))
                },
            ),
        )
        .route(
            "/annotations/{id}/{ann_id}",
            patch(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path((id, ann_id)): Path<(i64, String)>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "book_id": id, "annotation_id": ann_id, "patched": body })))
                },
            )
            .delete(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path((id, ann_id)): Path<(i64, String)>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "book_id": id, "annotation_id": ann_id, "deleted": true })))
                },
            ),
        )
        .route(
            "/api/annotations/devices",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "devices": ["kobo-libra"] })))
            }),
        )
        .route(
            "/api/v1/columns",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "items": [{ "id": 1, "name": "Genre" }] })))
            }),
        )
        .route(
            "/api/v1/columns/{col_id}/tree",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(col_id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "col_id": col_id, "tree": ["Fiction"] })))
                },
            ),
        )
        .route(
            "/api/v1/columns/{col_id}/books",
            get(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(col_id): Path<i64>,
                 Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "col_id": col_id, "value": params.get("value"), "items": [] })))
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/stop-reading",
            post(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "book_id": id, "in_progress": false })))
            }),
        )
        .route(
            "/api/v1/books/{id}/clear-position",
            post(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "book_id": id, "cleared": true })))
            }),
        )
        .route(
            "/api/v1/books/{id}/reading-sources",
            get(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "book_id": id, "sources": ["kosync"] })))
            }),
        )
        .route(
            "/api/v1/books/{id}/bookmark",
            get(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "book_id": id, "bookmark": "epubcfi(/6/4)" })))
            })
            .post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "book_id": id, "saved": body })))
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/my-library",
            get(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "book_id": id, "in_my_library": false })))
            })
            .put(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "book_id": id, "in_my_library": true })))
            })
            .delete(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "book_id": id, "in_my_library": false })))
            }),
        )
        .route(
            "/api/v1/books/my-library/batch",
            post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "ok": true, "batch": body })))
            }),
        )
        .route(
            "/api/v1/shelves/{id}/available-books",
            get(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "shelf_id": id, "q": params.get("q"), "items": [] })))
                },
            ),
        )
        .route(
            "/api/v1/shelves/{id}/order",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "shelf_id": id, "order": body["order"] })))
                },
            ),
        )
        .route(
            "/api/v1/shelves/{shelf_id}/series/{series_id}",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path((shelf_id, series_id)): Path<(i64, i64)>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "shelf_id": shelf_id, "series_id": series_id, "added": 3 })))
                },
            ),
        )
        .route(
            "/api/v1/magicshelf/{id}/kobo-sync",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "id": id, "kobo_sync": body["kobo_sync"] })))
                },
            ),
        )
        .route(
            "/api/v1/magicshelves/{id}/visibility",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    let visible = body["visible"].as_bool().unwrap_or(true);
                    (StatusCode::OK, Json(json!({ "id": id, "is_hidden": !visible })))
                },
            ),
        )
        .route(
            "/magicshelf/{id}/duplicate",
            post(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "duplicated_from": id, "id": id + 100 })))
            }),
        )
        .route(
            "/magicshelf/preview",
            post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "count": 5, "rules": body["rules"] })))
            }),
        )
        // --- Issue #7: Tasks, Stats, Duplicates, Notices, Account, Devices, Admin ---
        .route(
            "/api/v1/tasks",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "items": [{ "id": "task-1", "status": "running" }] })))
            }),
        )
        .route(
            "/api/v1/tasks/{task_id}/cancel",
            post(|State(st): State<MockState>, headers: HeaderMap, Path(_task_id): Path<String>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return code;
                }
                StatusCode::NO_CONTENT
            }),
        )
        .route(
            "/api/v1/about",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "counts": { "books": 120, "authors": 45 } })))
            }),
        )
        .route(
            "/api/v1/duplicates",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "groups": [] })))
            }),
        )
        .route(
            "/api/v1/duplicates/scan",
            post(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "ok": true, "task_id": "dup-1" })))
            }),
        )
        .route(
            "/api/v1/notices",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "items": [{ "id": 9, "message": "Welcome" }] })))
            }),
        )
        .route(
            "/api/v1/notices/{id}/dismiss",
            post(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "dismissed": id })))
            }),
        )
        .route(
            "/cwa-scheduled/upcoming",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "jobs": ["convert_library"] })))
            }),
        )
        .route(
            "/cwa-stats-export-csv/{tab}",
            get(|State(st): State<MockState>, headers: HeaderMap, Path(tab): Path<String>| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, HeaderMap::new(), String::new());
                }
                let mut h = HeaderMap::new();
                h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
                (StatusCode::OK, h, format!("tab,count\n{tab},12\n"))
            }),
        )
        .route(
            "/api/v1/auth/me",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "username": "alice", "is_admin": true })))
            }),
        )
        .route(
            "/api/v1/auth/config",
            get(|| async {
                Json(json!({ "instance_name": "Calibre Home", "mail_configured": true }))
            }),
        )
        .route(
            "/api/v1/account",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "username": "alice", "locale": "en" })))
            }),
        )
        .route(
            "/api/v1/account/{section}",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(section): Path<String>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "section": section, "updated": body })))
                },
            ),
        )
        .route(
            "/api/v1/account/kobo-sync-token",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "token": "kobo-abc" })))
            })
            .post(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "token": "kobo-new" })))
            })
            .delete(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "revoked": true })))
            }),
        )
        .route(
            "/api/v1/devices/koreader",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "devices": [{ "id": "kr-1" }] })))
            }),
        )
        .route(
            "/api/v1/devices/koreader/pair",
            post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "paired": true, "body": body })))
            }),
        )
        .route(
            "/api/v1/devices/{public_id}/sleep-screen",
            get(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<String>| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "device": id, "enabled": true })))
            })
            .post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<String>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (StatusCode::OK, Json(json!({ "device": id, "updated": body })))
                },
            )
            .delete(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<String>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "device": id, "deleted": true })))
            }),
        )
        .route(
            "/api/v1/admin/users",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "items": [{ "id": 1, "name": "alice" }] })))
            }),
        )
        .route(
            "/api/v1/admin/config",
            put(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "saved": body })))
            }),
        )
        .route(
            "/api/v1/admin/users/{id}",
            delete(|State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "deleted_user": id })))
            }),
        )
        .with_state(state)
}

#[tokio::test]
async fn m3_metadata_conversion_and_ereader_tools() {
    let base_url = spawn_mock_server(build_cwng_m3_mock(MockState::default())).await;
    let server = make_server(&base_url);

    // Get metadata snapshot
    let meta = extract_json(
        server
            .cwng_get_book_metadata(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(meta["id"], 42);
    assert_eq!(meta["title"], "Dune");

    // Update metadata with custom columns & identifiers
    let mut custom = Map::new();
    custom.insert("custom_column_1".to_string(), json!("Classic"));
    let updated = extract_json(
        server
            .cwng_update_book_metadata(Parameters(UpdateBookMetadataParams {
                book_id: 42,
                title: Some("Dune (Deluxe)".to_string()),
                authors: Some(vec!["Frank Herbert".to_string()]),
                tags: Some(vec!["Sci-Fi".to_string()]),
                identifiers: Some(vec![BookIdentifier {
                    id_type: "isbn".to_string(),
                    val: "9780441172719".to_string(),
                }]),
                list_mode: Some(MetadataListMode::Add),
                custom_columns: Some(custom),
                ..Default::default()
            }))
            .await,
    );
    assert_eq!(updated["updated"]["title"], "Dune (Deluxe)");
    assert_eq!(updated["updated"]["list_mode"], "add");
    assert_eq!(updated["updated"]["custom_column_1"], "Classic");
    assert_eq!(updated["updated"]["identifiers"][0]["type"], "isbn");

    // Validation errors on update_book_metadata
    let err = extract_error_text(
        server
            .cwng_update_book_metadata(Parameters(UpdateBookMetadataParams {
                book_id: 42,
                rating: Some(12),
                ..Default::default()
            }))
            .await,
    );
    assert!(err.contains("between 0 and 10"));

    let err_empty = extract_error_text(
        server
            .cwng_update_book_metadata(Parameters(UpdateBookMetadataParams {
                book_id: 42,
                ..Default::default()
            }))
            .await,
    );
    assert!(err_empty.contains("at least one metadata field"));

    // Typeahead
    let ta = extract_json(
        server
            .cwng_metadata_typeahead(Parameters(MetadataTypeaheadParams {
                field: TypeaheadField::Tags,
                q: "sci".to_string(),
            }))
            .await,
    );
    assert_eq!(ta["field"], "tags");
    assert_eq!(ta["q"], "sci");

    // ISBN candidates & external metadata
    let isbn = extract_json(
        server
            .cwng_extract_isbn_candidates(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(isbn["candidates"][0], "9780441172719");

    let providers = extract_json(server.cwng_list_metadata_providers().await);
    assert_eq!(providers[0]["id"], "google");

    let ext = extract_json(
        server
            .cwng_search_external_metadata(Parameters(SearchExternalMetadataParams {
                query: "Dune".to_string(),
                locale: Some("en".to_string()),
            }))
            .await,
    );
    assert_eq!(ext["query"], "Dune");
    assert_eq!(ext["locale"], "en");

    // Cover via URL and via base64 multipart upload
    let cov_url = extract_json(
        server
            .cwng_set_book_cover(Parameters(SetBookCoverParams {
                book_id: 42,
                url: Some("https://example.com/dune.jpg".to_string()),
                image_base64: None,
                filename: None,
                content_type: None,
            }))
            .await,
    );
    assert_eq!(cov_url["mode"], "url");

    let cov_upload = extract_json(
        server
            .cwng_set_book_cover(Parameters(SetBookCoverParams {
                book_id: 42,
                url: None,
                image_base64: Some(BASE64_STANDARD.encode(FAKE_JPEG)),
                filename: Some("dune.jpg".to_string()),
                content_type: Some("image/jpeg".to_string()),
            }))
            .await,
    );
    assert_eq!(cov_upload["mode"], "upload");
    assert_eq!(cov_upload["has_file"], true);

    // Format conversion + validation
    let conv = extract_json(
        server
            .cwng_convert_book(Parameters(ConvertBookParams {
                book_id: 42,
                from_format: "AZW3".to_string(),
                to_format: "EPUB".to_string(),
            }))
            .await,
    );
    assert_eq!(conv["ok"], true);
    assert_eq!(conv["task_id"], "conv-123");

    let same_fmt_err = extract_error_text(
        server
            .cwng_convert_book(Parameters(ConvertBookParams {
                book_id: 42,
                from_format: "EPUB".to_string(),
                to_format: "epub".to_string(),
            }))
            .await,
    );
    assert!(same_fmt_err.contains("different"));

    // Delete format & book
    let del_fmt = extract_json(
        server
            .cwng_delete_book_format(Parameters(DeleteBookFormatParams {
                book_id: 42,
                format: "MOBI".to_string(),
            }))
            .await,
    );
    assert_eq!(del_fmt["format"], "MOBI");

    let bad_fmt_err = extract_error_text(
        server
            .cwng_delete_book_format(Parameters(DeleteBookFormatParams {
                book_id: 42,
                format: "../etc".to_string(),
            }))
            .await,
    );
    assert!(bad_fmt_err.contains("single path segment"));

    let del_book = extract_json(
        server
            .cwng_delete_book(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(del_book["deleted"], true);

    // E-reader send, recipients, device delivery
    let sent = extract_json(
        server
            .cwng_send_to_ereader(Parameters(SendToEreaderParams {
                book_id: 42,
                format: "EPUB".to_string(),
                convert: Some(true),
                emails: Some("reader@kindle.com".to_string()),
            }))
            .await,
    );
    assert_eq!(sent["ok"], true);
    assert_eq!(sent["request"]["emails"], "reader@kindle.com");

    let recipients = extract_json(server.cwng_list_send_recipients().await);
    assert_eq!(recipients["others"][0]["name"], "bob");

    let dev = extract_json(
        server
            .cwng_queue_device_delivery(Parameters(QueueDeviceDeliveryParams {
                book_id: 42,
                device_id: "kobo-1".to_string(),
            }))
            .await,
    );
    assert_eq!(dev["device"], "kobo-1");

    // Tag rename & delete
    let renamed = extract_json(
        server
            .cwng_rename_tag(Parameters(RenameTagParams {
                tag_id: 7,
                name: "Science Fiction".to_string(),
                merge: Some(true),
            }))
            .await,
    );
    assert_eq!(renamed["name"], "Science Fiction");
    assert_eq!(renamed["merged"], true);

    let deleted_tag = extract_json(
        server
            .cwng_delete_tag(Parameters(TagIdParams { tag_id: 7 }))
            .await,
    );
    assert_eq!(deleted_tag["deleted"], true);
}

#[tokio::test]
async fn m3_files_annotations_columns_and_library_tools() {
    let base_url = spawn_mock_server(build_cwng_m3_mock(MockState::default())).await;
    let server = make_server(&base_url);

    // Upload via base64
    let up_b64 = extract_json(
        server
            .cwng_upload_book(Parameters(UploadBookParams {
                filename: Some("dune.epub".to_string()),
                content_base64: Some(BASE64_STANDARD.encode(FAKE_EPUB)),
                file_path: None,
                content_type: Some("application/epub+zip".to_string()),
            }))
            .await,
    );
    assert_eq!(up_b64["has_file"], true);

    // Upload via local file_path
    let tmp_in = std::env::temp_dir().join("cwng_m3_test_upload.epub");
    std::fs::write(&tmp_in, FAKE_EPUB).expect("write temp upload");
    let up_file = extract_json(
        server
            .cwng_upload_book(Parameters(UploadBookParams {
                filename: None,
                content_base64: None,
                file_path: Some(tmp_in.to_string_lossy().into_owned()),
                content_type: None,
            }))
            .await,
    );
    let _ = std::fs::remove_file(&tmp_in);
    assert_eq!(up_file["has_file"], true);

    // Add format
    let add_fmt = extract_json(
        server
            .cwng_add_book_format(Parameters(AddBookFormatParams {
                book_id: 42,
                filename: Some("dune.pdf".to_string()),
                content_base64: Some(BASE64_STANDARD.encode(FAKE_EPUB)),
                file_path: None,
                content_type: None,
            }))
            .await,
    );
    assert_eq!(add_fmt["book_id"], 42);
    assert_eq!(add_fmt["has_file"], true);

    // Download metadata-only, inline base64, and output_path
    let dl_meta = extract_json(
        server
            .cwng_download_book(Parameters(DownloadBookParams {
                book_id: 42,
                format: "EPUB".to_string(),
                output_path: None,
                include_base64: None,
            }))
            .await,
    );
    assert_eq!(dl_meta["size_bytes"], FAKE_EPUB.len());
    assert_eq!(dl_meta["filename"], "book-42.epub");
    assert!(dl_meta.get("content_base64").is_none());

    let dl_b64 = extract_json(
        server
            .cwng_download_book(Parameters(DownloadBookParams {
                book_id: 42,
                format: "EPUB".to_string(),
                output_path: None,
                include_base64: Some(true),
            }))
            .await,
    );
    assert_eq!(dl_b64["content_base64"], BASE64_STANDARD.encode(FAKE_EPUB));

    let tmp_out = std::env::temp_dir().join("cwng_m3_test_download.epub");
    let dl_saved = extract_json(
        server
            .cwng_download_book(Parameters(DownloadBookParams {
                book_id: 42,
                format: "EPUB".to_string(),
                output_path: Some(tmp_out.to_string_lossy().into_owned()),
                include_base64: None,
            }))
            .await,
    );
    assert_eq!(dl_saved["saved_to"], tmp_out.to_string_lossy().as_ref());
    assert_eq!(std::fs::read(&tmp_out).expect("read saved"), FAKE_EPUB);
    let _ = std::fs::remove_file(&tmp_out);

    // Export books (CSV & JSON)
    let exp_csv = extract_json(
        server
            .cwng_export_books(Parameters(ExportBooksParams {
                format: BookExportFormat::Csv,
                book_ids: Some(vec![1, 2]),
                filter: None,
                output_path: None,
            }))
            .await,
    );
    assert_eq!(exp_csv["export_count"], "2");
    assert!(exp_csv["content"].as_str().unwrap().contains("Dune"));

    let exp_json = extract_json(
        server
            .cwng_export_books(Parameters(ExportBooksParams {
                format: BookExportFormat::Json,
                book_ids: None,
                filter: None,
                output_path: None,
            }))
            .await,
    );
    assert_eq!(exp_json["data"][0]["title"], "Dune");

    // Annotations
    let anns = extract_json(
        server
            .cwng_list_annotations(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(anns["annotations"][0]["id"], "a1");

    let ann_md = extract_json(
        server
            .cwng_export_annotations(Parameters(ExportAnnotationsParams {
                book_id: 42,
                format: AnnotationExportFormat::Md,
            }))
            .await,
    );
    assert!(ann_md["content"].as_str().unwrap().contains("mind-killer"));

    let ann_json = extract_json(
        server
            .cwng_export_annotations(Parameters(ExportAnnotationsParams {
                book_id: 42,
                format: AnnotationExportFormat::Json,
            }))
            .await,
    );
    assert_eq!(ann_json["format"], "json");

    let ann_created = extract_json(
        server
            .cwng_create_annotation(Parameters(CreateAnnotationParams {
                book_id: 42,
                annotation: json!({ "text": "Spice" }),
            }))
            .await,
    );
    assert_eq!(ann_created["id"], "a2");

    let ann_updated = extract_json(
        server
            .cwng_update_annotation(Parameters(UpdateAnnotationParams {
                book_id: 42,
                annotation_id: "a2".to_string(),
                patch: json!({ "note": "Important" }),
            }))
            .await,
    );
    assert_eq!(ann_updated["patched"]["note"], "Important");

    let ann_deleted = extract_json(
        server
            .cwng_delete_annotation(Parameters(DeleteAnnotationParams {
                book_id: 42,
                annotation_id: "a2".to_string(),
            }))
            .await,
    );
    assert_eq!(ann_deleted["deleted"], true);

    let ann_devs = extract_json(server.cwng_list_annotation_devices().await);
    assert_eq!(ann_devs["devices"][0], "kobo-libra");

    // Custom columns
    let cols = extract_json(server.cwng_list_custom_columns().await);
    assert_eq!(cols["items"][0]["name"], "Genre");

    let col_tree = extract_json(
        server
            .cwng_get_custom_column_tree(Parameters(CustomColumnIdParams { col_id: 1 }))
            .await,
    );
    assert_eq!(col_tree["tree"][0], "Fiction");

    let col_books = extract_json(
        server
            .cwng_list_custom_column_books(Parameters(CustomColumnBooksParams {
                col_id: 1,
                value: "Fiction".to_string(),
                page: Some(1),
                per_page: Some(20),
                sort: None,
            }))
            .await,
    );
    assert_eq!(col_books["value"], "Fiction");

    // Reading position, bookmarks, personal library, shelf & magic shelf extras
    assert_eq!(
        extract_json(
            server
                .cwng_stop_reading(Parameters(BookIdParams { book_id: 42 }))
                .await
        )["in_progress"],
        false
    );
    assert_eq!(
        extract_json(
            server
                .cwng_clear_reading_position(Parameters(BookIdParams { book_id: 42 }))
                .await
        )["cleared"],
        true
    );
    assert_eq!(
        extract_json(
            server
                .cwng_get_reading_sources(Parameters(BookIdParams { book_id: 42 }))
                .await
        )["sources"][0],
        "kosync"
    );
    assert_eq!(
        extract_json(
            server
                .cwng_get_book_bookmark(Parameters(BookIdParams { book_id: 42 }))
                .await
        )["bookmark"],
        "epubcfi(/6/4)"
    );
    assert_eq!(
        extract_json(
            server
                .cwng_set_book_bookmark(Parameters(SetBookBookmarkParams {
                    book_id: 42,
                    format: "EPUB".to_string(),
                    bookmark: "epubcfi(/6/8)".to_string(),
                }))
                .await
        )["saved"]["bookmark"],
        "epubcfi(/6/8)"
    );

    assert_eq!(
        extract_json(
            server
                .cwng_my_library_membership(Parameters(MyLibraryMembershipParams {
                    book_id: 42,
                    action: MyLibrarySingleAction::Add,
                }))
                .await
        )["in_my_library"],
        true
    );
    assert_eq!(
        extract_json(
            server
                .cwng_batch_my_library(Parameters(BatchMyLibraryParams {
                    action: MyLibraryBatchAction::Remove,
                    book_ids: vec![42, 43],
                }))
                .await
        )["ok"],
        true
    );

    assert_eq!(
        extract_json(
            server
                .cwng_list_shelf_available_books(Parameters(ShelfAvailableBooksParams {
                    shelf_id: 5,
                    q: Some("dune".to_string()),
                    page: Some(1),
                }))
                .await
        )["q"],
        "dune"
    );
    assert_eq!(
        extract_json(
            server
                .cwng_reorder_shelf(Parameters(ReorderShelfParams {
                    shelf_id: 5,
                    order: vec![42, 7],
                }))
                .await
        )["order"][0],
        42
    );
    assert_eq!(
        extract_json(
            server
                .cwng_add_series_to_shelf(Parameters(ShelfSeriesParams {
                    shelf_id: 5,
                    series_id: 3,
                }))
                .await
        )["added"],
        3
    );
    assert_eq!(
        extract_json(
            server
                .cwng_set_magic_shelf_kobo_sync(Parameters(SetMagicShelfKoboSyncParams {
                    shelf_id: 10,
                    kobo_sync: true,
                }))
                .await
        )["kobo_sync"],
        true
    );
    assert_eq!(
        extract_json(
            server
                .cwng_set_magic_shelf_visibility(Parameters(SetMagicShelfVisibilityParams {
                    shelf_id: 10,
                    visible: false,
                }))
                .await
        )["is_hidden"],
        true
    );
    assert_eq!(
        extract_json(
            server
                .cwng_duplicate_magic_shelf(Parameters(ShelfIdParams { shelf_id: 10 }))
                .await
        )["id"],
        110
    );
    assert_eq!(
        extract_json(
            server
                .cwng_preview_magic_shelf(Parameters(PreviewMagicShelfParams {
                    rules: json!([{ "field": "tag", "op": "is", "value": "Sci-Fi" }]),
                }))
                .await
        )["count"],
        5
    );
}

#[tokio::test]
async fn m3_tasks_stats_account_devices_and_admin_tools() {
    let base_url = spawn_mock_server(build_cwng_m3_mock(MockState::default())).await;
    let server = make_server(&base_url);

    // Tasks
    let tasks = extract_json(server.cwng_list_tasks().await);
    assert_eq!(tasks["items"][0]["id"], "task-1");

    let cancelled = extract_json(
        server
            .cwng_cancel_task(Parameters(TaskIdParams {
                task_id: "task-1".to_string(),
            }))
            .await,
    );
    assert_eq!(cancelled["ok"], true);
    assert_eq!(cancelled["status"], 204);

    // Stats, duplicates, notices, scheduled jobs, CWA CSV
    assert_eq!(
        extract_json(server.cwng_get_library_stats().await)["counts"]["books"],
        120
    );
    assert!(extract_json(server.cwng_list_duplicates().await)["groups"].is_array());
    assert_eq!(
        extract_json(server.cwng_trigger_duplicate_scan().await)["task_id"],
        "dup-1"
    );
    assert_eq!(
        extract_json(server.cwng_list_notices().await)["items"][0]["id"],
        9
    );
    assert_eq!(
        extract_json(
            server
                .cwng_dismiss_notice(Parameters(NoticeIdParams { notice_id: 9 }))
                .await
        )["dismissed"],
        9
    );
    assert_eq!(
        extract_json(server.cwng_list_scheduled_jobs().await)["jobs"][0],
        "convert_library"
    );
    let csv = extract_json(
        server
            .cwng_export_cwa_stats_csv(Parameters(ExportCwaStatsCsvParams {
                tab_name: "conversion".to_string(),
                output_path: None,
            }))
            .await,
    );
    assert!(csv["csv"].as_str().unwrap().contains("conversion,12"));

    // User, auth config, account
    assert_eq!(
        extract_json(server.cwng_get_current_user().await)["username"],
        "alice"
    );
    assert_eq!(
        extract_json(server.cwng_get_auth_config().await)["instance_name"],
        "Calibre Home"
    );
    assert_eq!(
        extract_json(server.cwng_get_account().await)["locale"],
        "en"
    );
    let acc_upd = extract_json(
        server
            .cwng_update_account(Parameters(UpdateAccountParams {
                section: AccountSection::Preferences,
                payload: json!({ "theme": "dark" }),
            }))
            .await,
    );
    assert_eq!(acc_upd["section"], "preferences");
    assert_eq!(acc_upd["updated"]["theme"], "dark");

    // Kobo & KOReader & sleep screen
    assert_eq!(
        extract_json(
            server
                .cwng_manage_kobo_sync_token(Parameters(KoboSyncTokenParams {
                    action: KoboTokenAction::Get,
                    payload: None,
                }))
                .await
        )["token"],
        "kobo-abc"
    );
    assert_eq!(
        extract_json(
            server
                .cwng_manage_kobo_sync_token(Parameters(KoboSyncTokenParams {
                    action: KoboTokenAction::Generate,
                    payload: None,
                }))
                .await
        )["token"],
        "kobo-new"
    );
    assert_eq!(
        extract_json(
            server
                .cwng_manage_kobo_sync_token(Parameters(KoboSyncTokenParams {
                    action: KoboTokenAction::Revoke,
                    payload: None,
                }))
                .await
        )["revoked"],
        true
    );

    assert_eq!(
        extract_json(
            server
                .cwng_koreader_devices(Parameters(KoreaderDevicesParams::default()))
                .await
        )["devices"][0]["id"],
        "kr-1"
    );
    assert_eq!(
        extract_json(
            server
                .cwng_koreader_devices(Parameters(KoreaderDevicesParams {
                    method: Some(HttpMethod::Post),
                    subpath: Some("pair".to_string()),
                    query: None,
                    body: Some(json!({ "code": "1234" })),
                }))
                .await
        )["paired"],
        true
    );

    assert_eq!(
        extract_json(
            server
                .cwng_device_sleep_screen(Parameters(DeviceSleepScreenParams {
                    public_id: "dev-1".to_string(),
                    action: SleepScreenAction::Get,
                    payload: None,
                }))
                .await
        )["enabled"],
        true
    );
    assert_eq!(
        extract_json(
            server
                .cwng_device_sleep_screen(Parameters(DeviceSleepScreenParams {
                    public_id: "dev-1".to_string(),
                    action: SleepScreenAction::Set,
                    payload: Some(json!({ "mode": "cover" })),
                }))
                .await
        )["updated"]["mode"],
        "cover"
    );
    assert_eq!(
        extract_json(
            server
                .cwng_device_sleep_screen(Parameters(DeviceSleepScreenParams {
                    public_id: "dev-1".to_string(),
                    action: SleepScreenAction::Delete,
                    payload: None,
                }))
                .await
        )["deleted"],
        true
    );

    // Admin tools + path traversal guard
    assert_eq!(
        extract_json(server.cwng_admin_list_users().await)["items"][0]["name"],
        "alice"
    );
    let admin_put = extract_json(
        server
            .cwng_admin_request(Parameters(AdminRequestParams {
                method: HttpMethod::Put,
                subpath: "config".to_string(),
                query: None,
                body: Some(json!({ "config_anonbrowse": 0 })),
            }))
            .await,
    );
    assert_eq!(admin_put["saved"]["config_anonbrowse"], 0);

    let admin_del = extract_json(
        server
            .cwng_admin_request(Parameters(AdminRequestParams {
                method: HttpMethod::Delete,
                subpath: "/users/9".to_string(),
                query: None,
                body: None,
            }))
            .await,
    );
    assert_eq!(admin_del["deleted_user"], 9);

    let traversal_err = extract_error_text(
        server
            .cwng_admin_request(Parameters(AdminRequestParams {
                method: HttpMethod::Get,
                subpath: "../auth/me".to_string(),
                query: None,
                body: None,
            }))
            .await,
    );
    assert!(traversal_err.contains("clean relative path"));
}

#[tokio::test]
async fn m3_tools_return_actionable_error_when_cwng_unconfigured() {
    let server = CalibreMcpServer::from_clients(None, None);

    let err1 = extract_error_text(
        server
            .cwng_get_book_metadata(Parameters(BookIdParams { book_id: 1 }))
            .await,
    );
    assert!(err1.contains("CWNG_URL"));

    let err2 = extract_error_text(server.cwng_list_tasks().await);
    assert!(err2.contains("CWNG_URL"));

    let err3 = extract_error_text(
        server
            .cwng_download_book(Parameters(DownloadBookParams {
                book_id: 1,
                format: "EPUB".to_string(),
                output_path: None,
                include_base64: None,
            }))
            .await,
    );
    assert!(err3.contains("CWNG_URL"));
}
