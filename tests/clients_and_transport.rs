use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Request, StatusCode, header},
    routing::{delete, get, post, put},
};
use clap::Parser;
use serde_json::{Value, json};
use tokio::sync::RwLock;
use tower::ServiceExt as _;

use calibre_web_next_mcp::{
    clients::{ClientError, CwngClient, CwngConfig, ShelfmarkClient, ShelfmarkConfig},
    config::Config,
    server::CalibreMcpServer,
    transport::build_http_router,
};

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

#[derive(Clone, Default)]
struct CwngMockState {
    csrf_calls: Arc<AtomicUsize>,
    login_calls: Arc<AtomicUsize>,
    active_session: Arc<RwLock<String>>,
    active_csrf: Arc<RwLock<String>>,
    fail_csrf_once: Arc<AtomicUsize>,
}

fn build_cwng_mock(state: CwngMockState) -> Router {
    Router::new()
        .route(
            "/api/v1/health",
            get(|| async { Json(json!({"status": "ok", "api": "v1"})) }),
        )
        .route(
            "/api/v1/auth/csrf",
            get(|State(st): State<CwngMockState>| async move {
                let n = st.csrf_calls.fetch_add(1, Ordering::SeqCst) + 1;
                let csrf = format!("csrf-token-{n}");
                *st.active_csrf.write().await = csrf.clone();
                let mut headers = HeaderMap::new();
                headers.insert(
                    header::SET_COOKIE,
                    HeaderValue::from_str(&format!("session=pre-auth-{n}; Path=/")).unwrap(),
                );
                (headers, Json(json!({ "csrf_token": csrf })))
            }),
        )
        .route(
            "/api/v1/auth/login",
            post(
                |State(st): State<CwngMockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    let expected_csrf = st.active_csrf.read().await.clone();
                    let got_csrf = headers
                        .get("X-CSRFToken")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    if got_csrf != expected_csrf {
                        return (
                            StatusCode::FORBIDDEN,
                            HeaderMap::new(),
                            Json(json!({"error": "Invalid CSRF token"})),
                        );
                    }
                    if body["username"] != "alice" || body["password"] != "super-secret-pw" {
                        return (
                            StatusCode::UNAUTHORIZED,
                            HeaderMap::new(),
                            Json(json!({"error": "Invalid credentials"})),
                        );
                    }
                    let n = st.login_calls.fetch_add(1, Ordering::SeqCst) + 1;
                    let sess = format!("session-auth-{n}");
                    *st.active_session.write().await = sess.clone();
                    let mut resp_headers = HeaderMap::new();
                    resp_headers.insert(
                        header::SET_COOKIE,
                        HeaderValue::from_str(&format!("session={sess}; Path=/")).unwrap(),
                    );
                    (
                        StatusCode::OK,
                        resp_headers,
                        Json(json!({"username": "alice", "id": 1})),
                    )
                },
            ),
        )
        .route(
            "/api/v1/auth/me",
            get(|State(st): State<CwngMockState>, headers: HeaderMap| async move {
                if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
                    && auth.starts_with("Basic ")
                {
                    return (StatusCode::OK, Json(json!({"username": "basic-user"})));
                }
                let expected = st.active_session.read().await.clone();
                let cookie = headers
                    .get(header::COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if expected.is_empty() || !cookie.contains(&expected) {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": "Session expired"})),
                    );
                }
                (StatusCode::OK, Json(json!({"username": "alice", "id": 1})))
            }),
        )
        .route(
            "/api/v1/books",
            get(|State(st): State<CwngMockState>, headers: HeaderMap| async move {
                let expected = st.active_session.read().await.clone();
                let cookie = headers
                    .get(header::COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if expected.is_empty() || !cookie.contains(&expected) {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": "Session expired"})),
                    );
                }
                (
                    StatusCode::OK,
                    Json(json!({"items": [{"id": 42, "title": "Dune"}], "total": 1})),
                )
            }),
        )
        .route(
            "/api/v1/shelves",
            post(
                |State(st): State<CwngMockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    if headers.contains_key(header::ORIGIN) || headers.contains_key(header::REFERER)
                    {
                        return (
                            StatusCode::FORBIDDEN,
                            Json(json!({"error": "Cross-site mutation rejected"})),
                        );
                    }
                    let expected_sess = st.active_session.read().await.clone();
                    let cookie = headers
                        .get(header::COOKIE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    if !cookie.contains(&expected_sess) {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({"error": "Session expired"})),
                        );
                    }
                    if st.fail_csrf_once.swap(0, Ordering::SeqCst) == 1 {
                        return (
                            StatusCode::FORBIDDEN,
                            Json(json!({"error": "CSRF token expired"})),
                        );
                    }
                    let expected_csrf = st.active_csrf.read().await.clone();
                    let got_csrf = headers
                        .get("X-CSRFToken")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    if got_csrf != expected_csrf {
                        return (
                            StatusCode::FORBIDDEN,
                            Json(json!({"error": "CSRF mismatch"})),
                        );
                    }
                    (StatusCode::OK, Json(json!({"id": 7, "name": body["name"]})))
                },
            ),
        )
        .route(
            "/api/v1/admin/only",
            get(|| async {
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": "Admin role required"})),
                )
            }),
        )
        .route(
            "/api/v1/books/1/read",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                // Basic auth write must NOT send X-CSRFToken per docs/api-coverage.md
                if headers.contains_key("X-CSRFToken") {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"error": "Basic write must not include X-CSRFToken"})),
                    );
                }
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if !auth.starts_with("Basic ") {
                    return (StatusCode::UNAUTHORIZED, Json(json!({"error": "no basic"})));
                }
                (StatusCode::OK, Json(json!({"read": body["read"]})))
            }),
        )
        .route(
            "/api/v1/books/1/rating",
            put(|Json(body): Json<Value>| async move {
                Json(json!({"personal_rating": body["rating"]}))
            }),
        )
        .route(
            "/api/v1/tags/9",
            delete(|| async { Json(json!({"id": 9, "deleted": true})) }),
        )
        .route(
            "/magicshelf",
            post(|headers: HeaderMap, body: String| async move {
                let ct = headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                assert!(ct.contains("application/x-www-form-urlencoded"));
                Json(json!({"received_form": body}))
            }),
        )
        .route(
            "/api/v1/upload",
            post(|headers: HeaderMap, body: axum::body::Bytes| async move {
                let ct = headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                assert!(ct.starts_with("multipart/form-data"));
                let text = String::from_utf8_lossy(&body);
                assert!(text.contains("book.epub"));
                assert!(text.contains("EPUB_DATA"));
                Json(json!({"queued": ["book.epub"], "errors": []}))
            }),
        )
        .route(
            "/download/42/epub",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "application/epub+zip"),
                        (
                            header::CONTENT_DISPOSITION,
                            "attachment; filename=\"dune.epub\"",
                        ),
                    ],
                    b"FAKE_EPUB_BYTES".to_vec(),
                )
            }),
        )
        .with_state(state)
}

#[tokio::test]
async fn cwng_session_login_csrf_persistence_and_singleflight_reauth() {
    let state = CwngMockState::default();
    let base_url = spawn_mock_server(build_cwng_mock(state.clone())).await;

    let cfg = CwngConfig::new(
        &base_url,
        Some("alice".into()),
        Some("super-secret-pw".into()),
        false,
        Duration::from_secs(5),
    )
    .expect("valid cwng config");
    let client = CwngClient::new(cfg).expect("cwng client");

    // First request triggers CSRF + login once.
    let me = client.me().await.expect("me");
    assert_eq!(me["username"], "alice");
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 1);

    // Mutating POST reuses cookie + sends X-CSRFToken without logging in again.
    let shelf: Value = client
        .post_json("/api/v1/shelves", &json!({"name": "Sci-Fi"}))
        .await
        .expect("create shelf");
    assert_eq!(shelf["name"], "Sci-Fi");
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 1);

    // Expire the server-side session and fire 5 concurrent requests.
    *state.active_session.write().await = "expired-session".to_string();

    let mut handles = Vec::new();
    for _ in 0..5 {
        let c = client.clone();
        handles.push(tokio::spawn(async move {
            c.get_json::<Value>("/api/v1/books").await
        }));
    }
    for handle in handles {
        let res = handle.await.expect("join").expect("books after re-auth");
        assert_eq!(res["total"], 1);
    }

    // Single-flight mutex guarantees exactly ONE re-login across all 5 concurrent callers.
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 2);

    // CSRF 403 error triggers a single re-auth and succeeds.
    state.fail_csrf_once.store(1, Ordering::SeqCst);
    let shelf2: Value = client
        .post_json("/api/v1/shelves", &json!({"name": "Fantasy"}))
        .await
        .expect("create shelf after csrf refresh");
    assert_eq!(shelf2["name"], "Fantasy");
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 3);

    // Non-CSRF permission 403 must NOT trigger a login attempt.
    let err = client
        .get_json::<Value>("/api/v1/admin/only")
        .await
        .expect_err("expected 403");
    assert!(matches!(
        err,
        ClientError::Api {
            status: StatusCode::FORBIDDEN,
            ..
        }
    ));
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn cwng_basic_auth_and_typed_helpers() {
    let state = CwngMockState::default();
    let base_url = spawn_mock_server(build_cwng_mock(state.clone())).await;

    let cfg = CwngConfig::new(
        &base_url,
        Some("alice".into()),
        Some("app-password".into()),
        true,
        Duration::from_secs(5),
    )
    .expect("valid cwng config");
    let client = CwngClient::new(cfg).expect("cwng client");

    // Basic auth skips /api/v1/auth/login completely.
    let health = client.health_check().await.expect("health_check");
    assert!(health.healthy);
    assert!(health.authenticated);
    assert_eq!(health.auth_mode, "basic");
    assert_eq!(health.username.as_deref(), Some("basic-user"));
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 0);

    // Basic write omits X-CSRFToken.
    let read_res: Value = client
        .post_json("/api/v1/books/1/read", &json!({"read": true}))
        .await
        .expect("basic write");
    assert_eq!(read_res["read"], true);

    // PUT, DELETE, form POST, multipart upload, binary download.
    let put_res: Value = client
        .put_json("/api/v1/books/1/rating", &json!({"rating": 8}))
        .await
        .expect("put_json");
    assert_eq!(put_res["personal_rating"], 8);

    let del_res: Value = client.delete_json("/api/v1/tags/9").await.expect("delete");
    assert_eq!(del_res["deleted"], true);

    let mut form = HashMap::new();
    form.insert("name", "Unread");
    let form_res: Value = client
        .post_form("/magicshelf", &form)
        .await
        .expect("post_form");
    assert!(
        form_res["received_form"]
            .as_str()
            .unwrap()
            .contains("name=Unread")
    );

    let upload_res: Value = client
        .upload_file(
            "/api/v1/upload",
            "file",
            "book.epub",
            Some("application/epub+zip"),
            b"EPUB_DATA".to_vec(),
        )
        .await
        .expect("upload_file");
    assert_eq!(upload_res["queued"][0], "book.epub");

    let downloaded = client
        .download_bytes("/download/42/epub")
        .await
        .expect("download_bytes");
    assert_eq!(downloaded.bytes.as_ref(), b"FAKE_EPUB_BYTES");
    assert_eq!(
        downloaded.content_type.as_deref(),
        Some("application/epub+zip")
    );
    assert_eq!(downloaded.filename.as_deref(), Some("dune.epub"));
}

#[derive(Clone, Default)]
struct ShelfmarkMockState {
    auth_check_calls: Arc<AtomicUsize>,
    status_calls: Arc<AtomicUsize>,
    login_calls: Arc<AtomicUsize>,
    active_session: Arc<RwLock<String>>,
}

fn build_shelfmark_mock(state: ShelfmarkMockState, expected_key: &'static str) -> Router {
    Router::new()
        .route(
            "/api/auth/check",
            get(|State(st): State<ShelfmarkMockState>| async move {
                st.auth_check_calls.fetch_add(1, Ordering::SeqCst);
                Json(json!({"authenticated": false}))
            }),
        )
        .route(
            "/api/auth/login",
            post(
                |State(st): State<ShelfmarkMockState>, Json(body): Json<Value>| async move {
                    if body["username"] != "admin" || body["password"] != "sm-secret" {
                        return (
                            StatusCode::UNAUTHORIZED,
                            HeaderMap::new(),
                            Json(json!({"error": "invalid"})),
                        );
                    }
                    let n = st.login_calls.fetch_add(1, Ordering::SeqCst) + 1;
                    let sess = format!("sm-session-{n}");
                    *st.active_session.write().await = sess.clone();
                    let mut headers = HeaderMap::new();
                    headers.insert(
                        header::SET_COOKIE,
                        HeaderValue::from_str(&format!("session={sess}; Path=/")).unwrap(),
                    );
                    (
                        StatusCode::OK,
                        headers,
                        Json(json!({"success": true, "user": "admin"})),
                    )
                },
            ),
        )
        .route(
            "/api/status",
            get(
                move |State(st): State<ShelfmarkMockState>, headers: HeaderMap| async move {
                    st.status_calls.fetch_add(1, Ordering::SeqCst);

                    let bearer_ok = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        == Some(&format!("Bearer {expected_key}"));
                    let api_key_ok = headers.get("X-Api-Key").and_then(|v| v.to_str().ok())
                        == Some(expected_key);

                    let expected_sess = st.active_session.read().await.clone();
                    let cookie_ok = !expected_sess.is_empty()
                        && headers
                            .get(header::COOKIE)
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|c| c.contains(&expected_sess));

                    if !((bearer_ok && api_key_ok) || cookie_ok) {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({"error": "Unauthorized"})),
                        );
                    }

                    (
                        StatusCode::OK,
                        Json(json!({
                            "queued": {"b1": {}},
                            "downloading": {},
                            "complete": {"b0": {}},
                            "error": {}
                        })),
                    )
                },
            ),
        )
        .with_state(state)
}

#[tokio::test]
async fn shelfmark_api_key_headers_and_status_health_check() {
    let state = ShelfmarkMockState::default();
    let base_url = spawn_mock_server(build_shelfmark_mock(state.clone(), "sm-key-123")).await;

    let cfg = ShelfmarkConfig::new(
        &base_url,
        Some("sm-key-123".into()),
        None,
        None,
        Duration::from_secs(5),
    )
    .expect("valid shelfmark config");
    let client = ShelfmarkClient::new(cfg).expect("shelfmark client");

    let health = client.health_check().await.expect("shelfmark health");
    assert!(health.healthy);
    assert_eq!(health.auth_mode, "api_key");
    assert_eq!(health.queue_counts.get("queued"), Some(&1));
    assert_eq!(health.queue_counts.get("complete"), Some(&1));

    // Must use /api/status and never /api/auth/check.
    assert_eq!(state.status_calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.auth_check_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn shelfmark_session_fallback_and_reauth_on_401() {
    let state = ShelfmarkMockState::default();
    let base_url = spawn_mock_server(build_shelfmark_mock(state.clone(), "unused-key")).await;

    let cfg = ShelfmarkConfig::new(
        &base_url,
        None,
        Some("admin".into()),
        Some("sm-secret".into()),
        Duration::from_secs(5),
    )
    .expect("valid shelfmark config");
    let client = ShelfmarkClient::new(cfg).expect("shelfmark client");

    let health = client.health_check().await.expect("initial health");
    assert_eq!(health.auth_mode, "session");
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 1);

    // Expire session and verify single re-auth.
    *state.active_session.write().await = "expired".to_string();
    let health2 = client.health_check().await.expect("health after re-auth");
    assert!(health2.healthy);
    assert_eq!(state.login_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn server_live_health_checks_both_services_without_leaking_secrets() {
    let cwng_state = CwngMockState::default();
    let cwng_url = spawn_mock_server(build_cwng_mock(cwng_state)).await;

    let sm_state = ShelfmarkMockState::default();
    let sm_url = spawn_mock_server(build_shelfmark_mock(sm_state, "top-secret-sm-key")).await;

    let cfg = Config::parse_from([
        "calibre-web-next-mcp",
        "--cwng-url",
        &cwng_url,
        "--cwng-username",
        "alice",
        "--cwng-password",
        "super-secret-pw",
        "--shelfmark-url",
        &sm_url,
        "--shelfmark-api-key",
        "top-secret-sm-key",
    ]);

    let server = CalibreMcpServer::new(cfg).expect("server");
    let report = server.live_health().await;
    let serialized = serde_json::to_string(&report).expect("serialize");
    let parsed: Value = serde_json::from_str(&serialized).expect("json");

    assert_eq!(parsed["status"], "ok");
    assert_eq!(parsed["cwng"]["status"], "ok");
    assert_eq!(parsed["cwng"]["details"]["username"], "alice");
    assert_eq!(parsed["shelfmark"]["status"], "ok");
    assert_eq!(parsed["shelfmark"]["details"]["auth_mode"], "api_key");

    // Ensure no secret material ever leaks into the health report.
    assert!(!serialized.contains("super-secret-pw"));
    assert!(!serialized.contains("top-secret-sm-key"));
    assert!(!serialized.contains("csrf-token"));
}

#[tokio::test]
async fn http_transport_healthz_and_bearer_auth_enforcement() {
    let cfg = Config::parse_from(["calibre-web-next-mcp", "--transport", "http"]);
    let server = CalibreMcpServer::new(cfg).expect("server");

    let app = build_http_router(server.clone(), Some("my-mcp-token".into()));

    // /healthz stays unauthenticated for K3s liveness/readiness probes.
    let health_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);

    // /mcp without Authorization header is rejected with 401 + WWW-Authenticate.
    let unauth_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth_resp.headers().get(header::WWW_AUTHENTICATE),
        Some(&HeaderValue::from_static("Bearer"))
    );

    // /mcp with wrong token is rejected with 401.
    let wrong_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::AUTHORIZATION, "Bearer wrong-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_resp.status(), StatusCode::UNAUTHORIZED);

    // /mcp with valid bearer token passes auth middleware (handled by rmcp, so not 401).
    let authed_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "localhost:8080")
                .header(header::AUTHORIZATION, "Bearer my-mcp-token")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let authed_status = authed_resp.status();
    let authed_body = axum::body::to_bytes(authed_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_ne!(authed_status, StatusCode::UNAUTHORIZED);
    assert!(
        authed_status.is_success(),
        "expected 2xx from MCP initialize, got {authed_status}: {}",
        String::from_utf8_lossy(&authed_body)
    );

    // Without bearer token configured, /mcp allows unauthenticated initialize.
    let open_app = build_http_router(server, None);
    let open_resp = open_app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "localhost:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let open_status = open_resp.status();
    let open_body = axum::body::to_bytes(open_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(
        open_status.is_success(),
        "expected 2xx on open /mcp, got {open_status}: {}",
        String::from_utf8_lossy(&open_body)
    );
}
