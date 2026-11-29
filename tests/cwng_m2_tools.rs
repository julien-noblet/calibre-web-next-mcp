use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect},
    routing::{get, post},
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
        cwng_catalog::{
            AdvancedSearchParams, BookIdParams, CoverResolution, GetBookCoverParams,
            GlobalLibraryParams, ListBooksParams, ListRatingsParams, ListTagsParams,
            TaxonomyListParams,
        },
        cwng_organization::{
            CreateMagicShelfParams, CreateShelfParams, GetMagicShelfParams, GetShelfParams,
            ListMagicShelvesParams, ReadStatus, SetBookRatingParams, SetBookReviewParams,
            SetHiddenParams, SetReadStatusParams, ShelfBookParams, ShelfIdParams,
            UpdateMagicShelfParams, UpdateShelfParams,
        },
    },
};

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

fn build_cwng_m2_mock(state: MockState) -> Router {
    Router::new()
        .route(
            "/api/v1/auth/csrf",
            get(|State(st): State<MockState>| async move {
                *st.csrf.write().await = "csrf-m2".to_string();
                let mut headers = HeaderMap::new();
                headers.insert(
                    header::SET_COOKIE,
                    HeaderValue::from_static("session=pre-auth; Path=/"),
                );
                (headers, Json(json!({ "csrf_token": "csrf-m2" })))
            }),
        )
        .route(
            "/api/v1/auth/login",
            post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                let got_csrf = headers
                    .get("X-CSRFToken")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if got_csrf != "csrf-m2" || body["username"] != "alice" {
                    return (
                        StatusCode::UNAUTHORIZED,
                        HeaderMap::new(),
                        Json(json!({ "error": "unauthorized" })),
                    );
                }
                *st.session.write().await = "sess-m2".to_string();
                let mut resp_headers = HeaderMap::new();
                resp_headers.insert(
                    header::SET_COOKIE,
                    HeaderValue::from_static("session=sess-m2; Path=/"),
                );
                (
                    StatusCode::OK,
                    resp_headers,
                    Json(json!({ "username": "alice", "id": 1 })),
                )
            }),
        )
        // --- Issue #4: Catalog, Search & Browse ---
        .route(
            "/api/v1/books",
            get(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "items": [{ "id": 42, "title": "Dune" }],
                            "total": 1,
                            "query": params,
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/library/global",
            get(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Query(params): Query<HashMap<String, String>>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "items": [{ "id": 99, "title": "Foundation", "in_my_library": false }],
                            "filter": params.get("filter"),
                            "total": 1,
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "id": id,
                            "title": "Dune",
                            "authors": ["Frank Herbert"],
                            "formats": ["EPUB"],
                            "read_status": "in_progress",
                        })),
                    )
                },
            ),
        )
        .route(
            "/cover/{id}",
            get(|Path(_id): Path<i64>| async move {
                (
                    [(header::CONTENT_TYPE, "image/jpeg")],
                    FAKE_JPEG.to_vec(),
                )
            }),
        )
        .route(
            "/cover/{id}/{resolution}",
            get(|Path((_id, res)): Path<(i64, String)>| async move {
                let ct = if res == "og" { "image/png" } else { "image/jpeg" };
                ([(header::CONTENT_TYPE, ct)], FAKE_JPEG.to_vec())
            }),
        )
        .route(
            "/api/v1/search/options",
            get(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, false) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (
                    StatusCode::OK,
                    Json(json!({ "tags": ["Sci-Fi"], "languages": ["eng"], "formats": ["EPUB"] })),
                )
            }),
        )
        .route(
            "/api/v1/search/advanced",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "items": [{ "id": 42, "title": "Dune" }], "echo": body })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/authors",
            get(
                |Query(params): Query<HashMap<String, String>>| async move {
                    Json(json!({ "items": [{ "id": 1, "name": "Frank Herbert", "count": 6 }], "query": params }))
                },
            ),
        )
        .route(
            "/api/v1/series",
            get(
                |Query(params): Query<HashMap<String, String>>| async move {
                    Json(json!({ "items": [{ "id": 2, "name": "Dune", "count": 6 }], "query": params }))
                },
            ),
        )
        .route(
            "/api/v1/publishers",
            get(
                |Query(params): Query<HashMap<String, String>>| async move {
                    Json(json!({ "items": [{ "id": 3, "name": "Chilton Books", "count": 1 }], "query": params }))
                },
            ),
        )
        .route(
            "/api/v1/tags",
            get(|| async { Json(json!({ "items": [{ "id": 10, "name": "Sci-Fi", "count": 20 }] })) }),
        )
        .route(
            "/api/v1/tags/tree",
            get(|| async {
                Json(json!({ "hierarchical": true, "items": [{ "name": "Fiction", "children": [] }] }))
            }),
        )
        .route(
            "/api/v1/languages",
            get(|| async { Json(json!({ "items": [{ "id": "eng", "name": "English", "count": 50 }] })) }),
        )
        .route(
            "/api/v1/formats",
            get(|| async { Json(json!({ "items": [{ "id": "EPUB", "name": "EPUB", "count": 45 }] })) }),
        )
        .route(
            "/api/v1/ratings",
            get(|| async { Json(json!({ "items": [{ "id": 5, "name": "5★", "count": 12 }] })) }),
        )
        .route(
            "/api/v1/personal-ratings",
            get(|| async { Json(json!({ "items": [{ "id": 10, "name": "5.0★", "count": 4 }] })) }),
        )
        // --- Issue #5: Reading Status, Ratings, Reviews, Archive/Favorite/Hidden ---
        .route(
            "/api/v1/books/{id}/read-status",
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
                            "book_id": id,
                            "read_status": body["status"],
                            "read": body["status"] == "finished",
                            "in_progress": body["status"] == "in_progress",
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/rating",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "personal_rating": 8 })),
                    )
                },
            )
            .put(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "personal_rating": body["rating"] })),
                    )
                },
            )
            .delete(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "personal_rating": null })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/review",
            get(
                |State(st): State<MockState>, headers: HeaderMap, Path(id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, false) {
                        return (code, Json(json!({ "error": "auth" }))).into_response();
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "review": "Masterpiece" })),
                    )
                        .into_response()
                },
            )
            .put(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path(id): Path<i64>,
                 Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" }))).into_response();
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "book_id": id, "review": body["review"] })),
                    )
                        .into_response()
                },
            )
            .delete(
                |State(st): State<MockState>, headers: HeaderMap, Path(_id): Path<i64>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return code.into_response();
                    }
                    StatusCode::NO_CONTENT.into_response()
                },
            ),
        )
        .route(
            "/api/v1/books/{id}/archived",
            post(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "archived": true })))
            }),
        )
        .route(
            "/api/v1/books/{id}/favorite",
            post(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return (code, Json(json!({ "error": "auth" })));
                }
                (StatusCode::OK, Json(json!({ "favorited": true })))
            }),
        )
        .route(
            "/api/v1/books/{id}/hidden",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    let hidden = body.get("hidden").and_then(Value::as_bool).unwrap_or(true);
                    (StatusCode::OK, Json(json!({ "hidden": hidden })))
                },
            ),
        )
        // --- Issue #5: Shelves & Magic Shelves ---
        .route(
            "/api/v1/shelves",
            get(|| async {
                Json(json!({ "items": [{ "id": 5, "name": "Sci-Fi Classics", "book_count": 3 }] }))
            })
            .post(
                |State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::CREATED,
                        Json(json!({
                            "id": 6,
                            "name": body["name"],
                            "is_public": body.get("is_public").and_then(Value::as_bool).unwrap_or(false),
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/shelves/{id}",
            get(
                |Path(id): Path<i64>, Query(params): Query<HashMap<String, String>>| async move {
                    Json(json!({
                        "id": id,
                        "name": "Sci-Fi Classics",
                        "items": [{ "id": 42, "title": "Dune" }],
                        "query": params,
                    }))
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
                        Json(json!({ "id": id, "name": body["name"], "is_public": body["is_public"] })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/shelves/{id}/delete",
            post(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return code.into_response();
                }
                StatusCode::NO_CONTENT.into_response()
            }),
        )
        .route(
            "/api/v1/books/{id}/shelves",
            get(|Path(id): Path<i64>| async move {
                Json(json!({ "book_id": id, "items": [{ "id": 5, "name": "Sci-Fi Classics" }] }))
            }),
        )
        .route(
            "/api/v1/shelves/{shelf_id}/books/{book_id}",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path((shelf_id, book_id)): Path<(i64, i64)>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "added": true, "shelf_id": shelf_id, "book_id": book_id })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/shelves/{shelf_id}/books/{book_id}/delete",
            post(
                |State(st): State<MockState>,
                 headers: HeaderMap,
                 Path((shelf_id, book_id)): Path<(i64, i64)>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return (code, Json(json!({ "error": "auth" })));
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "removed": true, "shelf_id": shelf_id, "book_id": book_id })),
                    )
                },
            ),
        )
        .route(
            "/api/v1/magicshelves",
            get(|Query(params): Query<HashMap<String, String>>| async move {
                Json(json!({
                    "items": [{ "id": 7, "name": "Unread Sci-Fi", "is_hidden": false }],
                    "manage": params.get("manage"),
                }))
            }),
        )
        .route(
            "/api/v1/magicshelves/rule-schema",
            get(|| async {
                Json(json!({ "fields": ["tag", "read_status", "rating"], "operators": ["eq", "contains"] }))
            }),
        )
        .route(
            "/api/v1/magicshelf/{id}",
            get(
                |Path(id): Path<i64>, Query(params): Query<HashMap<String, String>>| async move {
                    Json(json!({
                        "id": id,
                        "name": "Unread Sci-Fi",
                        "rules": [{ "field": "tag", "op": "eq", "value": "Sci-Fi" }],
                        "items": [{ "id": 42, "title": "Dune" }],
                        "query": params,
                    }))
                },
            ),
        )
        // Legacy magic shelf routes (302 -> HTML redirect or JSON)
        .route(
            "/magicshelf",
            post(
                |State(st): State<MockState>, headers: HeaderMap, Json(_body): Json<Value>| async move {
                    if let Err(code) = check_session(&st, &headers, true) {
                        return code.into_response();
                    }
                    Redirect::to("/magicshelf/7/page").into_response()
                },
            ),
        )
        .route(
            "/magicshelf/7/page",
            get(|| async { Html("<html><body>Magic shelf created</body></html>") }),
        )
        .route(
            "/magicshelf/{id}/edit",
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
                        Json(json!({ "id": id, "updated": true, "name": body["name"] })),
                    )
                },
            ),
        )
        .route(
            "/magicshelf/{id}/delete",
            post(|State(st): State<MockState>, headers: HeaderMap| async move {
                if let Err(code) = check_session(&st, &headers, true) {
                    return code.into_response();
                }
                Redirect::to("/magicshelf/deleted").into_response()
            }),
        )
        .route(
            "/magicshelf/deleted",
            get(|| async { Html("<html><body>Deleted</body></html>") }),
        )
        .with_state(state)
}

fn parse_text_json(result: &CallToolResult) -> Value {
    assert_ne!(
        result.is_error,
        Some(true),
        "expected success result, got error: {:?}",
        result.content
    );
    let ContentBlock::Text(text) = result.content.first().expect("at least one content block")
    else {
        panic!("expected text content block, got {:?}", result.content);
    };
    serde_json::from_str(&text.text).expect("valid JSON in tool text response")
}

fn assert_error_contains(result: &CallToolResult, needle: &str) {
    assert_eq!(result.is_error, Some(true), "expected tool error");
    let ContentBlock::Text(text) = result.content.first().expect("error text") else {
        panic!("expected text error block");
    };
    assert!(
        text.text.contains(needle),
        "expected error `{}` to contain `{needle}`",
        text.text
    );
}

#[tokio::test]
async fn cwng_tools_return_clear_error_when_unconfigured() {
    let server = CalibreMcpServer::from_clients(None, None);

    let res = server
        .cwng_list_books(Parameters(ListBooksParams::default()))
        .await;
    assert_error_contains(&res, "CWNG_URL");

    let res = server
        .cwng_set_read_status(Parameters(SetReadStatusParams {
            book_id: 1,
            status: ReadStatus::Finished,
        }))
        .await;
    assert_error_contains(&res, "CWNG_URL");

    let res = server.cwng_list_shelves().await;
    assert_error_contains(&res, "CWNG_URL");
}

#[tokio::test]
async fn cwng_catalog_and_browse_tools_work_end_to_end() {
    let base_url = spawn_mock_server(build_cwng_m2_mock(MockState::default())).await;
    let cwng = CwngClient::new(
        CwngConfig::new(
            &base_url,
            Some("alice".to_string()),
            Some("secret".to_string()),
            false,
            Duration::from_secs(5),
        )
        .unwrap(),
    )
    .unwrap();
    let server = CalibreMcpServer::from_clients(Some(cwng), None);

    // 1. cwng_list_books
    let books = parse_text_json(
        &server
            .cwng_list_books(Parameters(ListBooksParams {
                page: Some(2),
                per_page: Some(10),
                sort: Some("new".to_string()),
                search: Some("Dune".to_string()),
                filter: Some("discover".to_string()),
                show_hidden: Some(false),
                ..Default::default()
            }))
            .await,
    );
    assert_eq!(books["items"][0]["id"], 42);
    assert_eq!(books["query"]["sort"], "new");
    assert_eq!(books["query"]["filter"], "discover");
    assert_eq!(books["query"]["page"], "2");

    // 2. cwng_advanced_search with custom columns
    let mut custom = Map::new();
    custom.insert("custom_column_1".to_string(), json!("Hardcover"));
    let adv = parse_text_json(
        &server
            .cwng_advanced_search(Parameters(AdvancedSearchParams {
                title: Some("Dune".to_string()),
                include_tag: Some(vec!["Sci-Fi".to_string()]),
                rating_low: Some(4),
                custom_columns: Some(custom),
                ..Default::default()
            }))
            .await,
    );
    assert_eq!(adv["echo"]["title"], "Dune");
    assert_eq!(adv["echo"]["include_tag"][0], "Sci-Fi");
    assert_eq!(adv["echo"]["custom_column_1"], "Hardcover");

    // 3. cwng_get_search_options & cwng_get_book
    let opts = parse_text_json(&server.cwng_get_search_options().await);
    assert_eq!(opts["formats"][0], "EPUB");

    let book = parse_text_json(
        &server
            .cwng_get_book(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(book["title"], "Dune");
    assert_eq!(book["read_status"], "in_progress");

    // 4. cwng_get_book_cover returns base64 ImageContent
    let cover_res = server
        .cwng_get_book_cover(Parameters(GetBookCoverParams {
            book_id: 42,
            resolution: Some(CoverResolution::Og),
        }))
        .await;
    assert_ne!(cover_res.is_error, Some(true));
    let ContentBlock::Image(img) = cover_res.content.first().expect("image block") else {
        panic!("expected ImageContent");
    };
    assert_eq!(img.mime_type, "image/png");
    assert_eq!(img.data, BASE64_STANDARD.encode(FAKE_JPEG));

    // 5. Taxonomy & browse endpoints
    let authors = parse_text_json(
        &server
            .cwng_list_authors(Parameters(TaxonomyListParams {
                q: Some("Herbert".to_string()),
                limit: Some(25),
                offset: Some(0),
                min_count: Some(1),
            }))
            .await,
    );
    assert_eq!(authors["items"][0]["name"], "Frank Herbert");
    assert_eq!(authors["query"]["q"], "Herbert");

    let series = parse_text_json(
        &server
            .cwng_list_series(Parameters(TaxonomyListParams::default()))
            .await,
    );
    assert_eq!(series["items"][0]["name"], "Dune");

    let publishers = parse_text_json(
        &server
            .cwng_list_publishers(Parameters(TaxonomyListParams::default()))
            .await,
    );
    assert_eq!(publishers["items"][0]["name"], "Chilton Books");

    let flat_tags = parse_text_json(
        &server
            .cwng_list_tags(Parameters(ListTagsParams {
                hierarchical: Some(false),
            }))
            .await,
    );
    assert_eq!(flat_tags["items"][0]["name"], "Sci-Fi");

    let tree_tags = parse_text_json(
        &server
            .cwng_list_tags(Parameters(ListTagsParams {
                hierarchical: Some(true),
            }))
            .await,
    );
    assert_eq!(tree_tags["hierarchical"], true);

    let langs = parse_text_json(&server.cwng_list_languages().await);
    assert_eq!(langs["items"][0]["id"], "eng");

    let fmts = parse_text_json(&server.cwng_list_formats().await);
    assert_eq!(fmts["items"][0]["id"], "EPUB");

    let household_ratings = parse_text_json(
        &server
            .cwng_list_ratings(Parameters(ListRatingsParams { personal: None }))
            .await,
    );
    assert_eq!(household_ratings["items"][0]["name"], "5★");

    let personal_ratings = parse_text_json(
        &server
            .cwng_list_ratings(Parameters(ListRatingsParams {
                personal: Some(true),
            }))
            .await,
    );
    assert_eq!(personal_ratings["items"][0]["id"], 10);

    let global = parse_text_json(
        &server
            .cwng_list_global_library(Parameters(GlobalLibraryParams {
                filter: Some("not_in_my_library".to_string()),
                ..Default::default()
            }))
            .await,
    );
    assert_eq!(global["filter"], "not_in_my_library");
    assert_eq!(global["items"][0]["id"], 99);
}

#[tokio::test]
async fn cwng_organization_and_shelves_tools_work_end_to_end() {
    let base_url = spawn_mock_server(build_cwng_m2_mock(MockState::default())).await;
    let cwng = CwngClient::new(
        CwngConfig::new(
            &base_url,
            Some("alice".to_string()),
            Some("secret".to_string()),
            false,
            Duration::from_secs(5),
        )
        .unwrap(),
    )
    .unwrap();
    let server = CalibreMcpServer::from_clients(Some(cwng), None);

    // 1. Reading status
    let status = parse_text_json(
        &server
            .cwng_set_read_status(Parameters(SetReadStatusParams {
                book_id: 42,
                status: ReadStatus::InProgress,
            }))
            .await,
    );
    assert_eq!(status["read_status"], "in_progress");
    assert_eq!(status["in_progress"], true);

    // 2. Rating get/set/clear/validation
    let rating = parse_text_json(
        &server
            .cwng_get_book_rating(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(rating["personal_rating"], 8);

    let updated_rating = parse_text_json(
        &server
            .cwng_set_book_rating(Parameters(SetBookRatingParams {
                book_id: 42,
                rating: Some(10),
            }))
            .await,
    );
    assert_eq!(updated_rating["personal_rating"], 10);

    let cleared_rating = parse_text_json(
        &server
            .cwng_set_book_rating(Parameters(SetBookRatingParams {
                book_id: 42,
                rating: None,
            }))
            .await,
    );
    assert!(cleared_rating["personal_rating"].is_null());

    let invalid_rating = server
        .cwng_set_book_rating(Parameters(SetBookRatingParams {
            book_id: 42,
            rating: Some(11),
        }))
        .await;
    assert_error_contains(&invalid_rating, "between 0 and 10");

    // 3. Review get/set/delete (204 No Content)
    let review = parse_text_json(
        &server
            .cwng_get_book_review(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(review["review"], "Masterpiece");

    let saved_review = parse_text_json(
        &server
            .cwng_set_book_review(Parameters(SetBookReviewParams {
                book_id: 42,
                review: Some("Still a masterpiece".to_string()),
            }))
            .await,
    );
    assert_eq!(saved_review["review"], "Still a masterpiece");

    let deleted_review = parse_text_json(
        &server
            .cwng_set_book_review(Parameters(SetBookReviewParams {
                book_id: 42,
                review: None,
            }))
            .await,
    );
    assert_eq!(deleted_review["ok"], true);
    assert_eq!(deleted_review["status"], 204);

    // 4. Archive / favorite / hidden
    let archived = parse_text_json(
        &server
            .cwng_toggle_archived(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(archived["archived"], true);

    let fav = parse_text_json(
        &server
            .cwng_toggle_favorite(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(fav["favorited"], true);

    let hidden = parse_text_json(
        &server
            .cwng_set_hidden(Parameters(SetHiddenParams {
                book_id: 42,
                hidden: Some(false),
            }))
            .await,
    );
    assert_eq!(hidden["hidden"], false);

    // 5. Regular shelves CRUD + book membership
    let shelves = parse_text_json(&server.cwng_list_shelves().await);
    assert_eq!(shelves["items"][0]["id"], 5);

    let shelf = parse_text_json(
        &server
            .cwng_get_shelf(Parameters(GetShelfParams {
                shelf_id: 5,
                page: Some(1),
                per_page: Some(20),
                sort: Some("abc".to_string()),
            }))
            .await,
    );
    assert_eq!(shelf["query"]["sort"], "abc");

    let created_shelf = parse_text_json(
        &server
            .cwng_create_shelf(Parameters(CreateShelfParams {
                name: "Favorites 2026".to_string(),
                is_public: Some(true),
            }))
            .await,
    );
    assert_eq!(created_shelf["id"], 6);
    assert_eq!(created_shelf["is_public"], true);

    let updated_shelf = parse_text_json(
        &server
            .cwng_update_shelf(Parameters(UpdateShelfParams {
                shelf_id: 6,
                name: "Renamed".to_string(),
                is_public: Some(false),
            }))
            .await,
    );
    assert_eq!(updated_shelf["name"], "Renamed");

    let book_shelves = parse_text_json(
        &server
            .cwng_get_book_shelves(Parameters(BookIdParams { book_id: 42 }))
            .await,
    );
    assert_eq!(book_shelves["items"][0]["id"], 5);

    let added = parse_text_json(
        &server
            .cwng_add_book_to_shelf(Parameters(ShelfBookParams {
                shelf_id: 5,
                book_id: 42,
            }))
            .await,
    );
    assert_eq!(added["added"], true);

    let removed = parse_text_json(
        &server
            .cwng_remove_book_from_shelf(Parameters(ShelfBookParams {
                shelf_id: 5,
                book_id: 42,
            }))
            .await,
    );
    assert_eq!(removed["removed"], true);

    let deleted_shelf = parse_text_json(
        &server
            .cwng_delete_shelf(Parameters(ShelfIdParams { shelf_id: 6 }))
            .await,
    );
    assert_eq!(deleted_shelf["ok"], true);
    assert_eq!(deleted_shelf["status"], 204);

    // 6. Smart / Magic shelves CRUD (including legacy 302 -> HTML redirects)
    let magic_list = parse_text_json(
        &server
            .cwng_list_magic_shelves(Parameters(ListMagicShelvesParams {
                include_hidden: Some(true),
            }))
            .await,
    );
    assert_eq!(magic_list["manage"], "1");
    assert_eq!(magic_list["items"][0]["id"], 7);

    let magic_schema = parse_text_json(&server.cwng_get_magic_shelf_schema().await);
    assert_eq!(magic_schema["fields"][0], "tag");

    let magic_shelf = parse_text_json(
        &server
            .cwng_get_magic_shelf(Parameters(GetMagicShelfParams {
                shelf_id: 7,
                page: Some(1),
                per_page: Some(15),
                sort: Some("new".to_string()),
                select_all: Some(false),
            }))
            .await,
    );
    assert_eq!(magic_shelf["id"], 7);
    assert_eq!(magic_shelf["query"]["sort"], "new");

    let created_magic = parse_text_json(
        &server
            .cwng_create_magic_shelf(Parameters(CreateMagicShelfParams {
                name: "Unread Sci-Fi".to_string(),
                rules: json!([{ "field": "tag", "op": "eq", "value": "Sci-Fi" }]),
                icon: Some("rocket".to_string()),
                is_public: Some(false),
                kobo_sync: Some(true),
            }))
            .await,
    );
    assert_eq!(created_magic["ok"], true);
    assert!(
        created_magic["url"]
            .as_str()
            .unwrap_or_default()
            .ends_with("/magicshelf/7/page")
    );

    let updated_magic = parse_text_json(
        &server
            .cwng_update_magic_shelf(Parameters(UpdateMagicShelfParams {
                shelf_id: 7,
                name: "Updated Sci-Fi".to_string(),
                rules: json!([{ "field": "tag", "op": "eq", "value": "Sci-Fi" }]),
                icon: None,
                is_public: Some(true),
                kobo_sync: Some(false),
            }))
            .await,
    );
    assert_eq!(updated_magic["updated"], true);
    assert_eq!(updated_magic["name"], "Updated Sci-Fi");

    let deleted_magic = parse_text_json(
        &server
            .cwng_delete_magic_shelf(Parameters(ShelfIdParams { shelf_id: 7 }))
            .await,
    );
    assert_eq!(deleted_magic["ok"], true);
}
