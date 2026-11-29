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
    auth::{
        HEADER_CWNG_PASSWORD, HEADER_CWNG_USERNAME, HEADER_SHELFMARK_API_KEY, RequestAuth,
        with_request_auth,
    },
    clients::{ClientError, CwngClient, CwngConfig, ShelfmarkClient, ShelfmarkConfig},
    config::{AllowedHosts, Config},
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

    let app = build_http_router(
        server.clone(),
        Some("my-mcp-token".into()),
        AllowedHosts::DefaultLoopback,
    );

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
    let open_app = build_http_router(server, None, AllowedHosts::DefaultLoopback);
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

fn extract_sse_json(body: &[u8]) -> Value {
    let text = String::from_utf8_lossy(body);
    if let Ok(v) = serde_json::from_str::<Value>(text.trim()) {
        return v;
    }
    for line in text.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            let trimmed = data.trim();
            if !trimmed.is_empty()
                && let Ok(v) = serde_json::from_str::<Value>(trimmed)
            {
                return v;
            }
        }
    }
    panic!("failed to extract JSON-RPC payload from response: {text}");
}

async fn mcp_http_call_tool(
    app: &Router,
    tool_name: &str,
    extra_headers: &[(&str, &str)],
) -> Value {
    // 1. Initialize session
    let init_resp = app
        .clone()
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
    assert!(init_resp.status().is_success());
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .expect("mcp-session-id header")
        .to_str()
        .unwrap()
        .to_owned();

    // 2. Send notifications/initialized
    let notif_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "localhost:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-session-id", &session_id)
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(notif_resp.status().is_success());

    // 3. Call tool with caller-provided auth headers
    let mut req_builder = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, "localhost:8080")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("mcp-session-id", &session_id);
    for (k, v) in extra_headers {
        req_builder = req_builder.header(*k, *v);
    }

    let body = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": {}
        }
    }))
    .unwrap();

    let call_resp = app
        .clone()
        .oneshot(req_builder.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    assert!(
        call_resp.status().is_success(),
        "expected 2xx from tools/call, got {}",
        call_resp.status()
    );
    let raw = axum::body::to_bytes(call_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    extract_sse_json(&raw)
}

#[tokio::test]
async fn http_per_user_headers_isolate_sessions_and_prevent_cross_user_leaks() {
    let cwng_logins = Arc::new(AtomicUsize::new(0));
    let cwng_logins_clone = cwng_logins.clone();

    // Multi-user CWNG mock: issues distinct session cookies per user and rejects wrong passwords.
    let cwng_app = Router::new()
        .route(
            "/api/v1/health",
            get(|| async { Json(json!({"status": "ok", "api": "v1"})) }),
        )
        .route(
            "/api/v1/auth/csrf",
            get(|| async {
                let mut headers = HeaderMap::new();
                headers.insert(
                    header::SET_COOKIE,
                    HeaderValue::from_static("session=pre-auth; Path=/"),
                );
                (headers, Json(json!({"csrf_token": "csrf-init"})))
            }),
        )
        .route(
            "/api/v1/auth/login",
            post(move |Json(body): Json<Value>| {
                let logins = cwng_logins_clone.clone();
                async move {
                    logins.fetch_add(1, Ordering::SeqCst);
                    let user = body["username"].as_str().unwrap_or("");
                    let pass = body["password"].as_str().unwrap_or("");
                    match (user, pass) {
                        ("alice", "alice-pw") => {
                            let mut h = HeaderMap::new();
                            h.insert(
                                header::SET_COOKIE,
                                HeaderValue::from_static("session=sess-alice; Path=/"),
                            );
                            (StatusCode::OK, h, Json(json!({"csrf_token": "csrf-alice"})))
                        }
                        ("bob", "bob-pw") => {
                            let mut h = HeaderMap::new();
                            h.insert(
                                header::SET_COOKIE,
                                HeaderValue::from_static("session=sess-bob; Path=/"),
                            );
                            (StatusCode::OK, h, Json(json!({"csrf_token": "csrf-bob"})))
                        }
                        _ => (
                            StatusCode::UNAUTHORIZED,
                            HeaderMap::new(),
                            Json(json!({"error": "invalid credentials"})),
                        ),
                    }
                }
            }),
        )
        .route(
            "/api/v1/auth/me",
            get(|headers: HeaderMap| async move {
                let cookie = headers
                    .get(header::COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if cookie.contains("session=sess-alice") {
                    (StatusCode::OK, Json(json!({"username": "alice"})))
                } else if cookie.contains("session=sess-bob") {
                    (StatusCode::OK, Json(json!({"username": "bob"})))
                } else {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": "unauthenticated"})),
                    )
                }
            }),
        );

    // Multi-user Shelfmark mock: accepts distinct API keys per user.
    let sm_app = Router::new().route(
        "/api/status",
        get(|headers: HeaderMap| async move {
            match headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
                Some("alice-sm-key") => (StatusCode::OK, Json(json!({"queued": {"a1": {}}}))),
                Some("bob-sm-key") => (
                    StatusCode::OK,
                    Json(json!({"queued": {"b1": {}, "b2": {}}})),
                ),
                _ => (StatusCode::UNAUTHORIZED, Json(json!({"error": "bad key"}))),
            }
        }),
    );

    let cwng_url = spawn_mock_server(cwng_app).await;
    let sm_url = spawn_mock_server(sm_app).await;

    // Zero-secret MCP server: ONLY URLs are configured on the server!
    let cfg = Config::parse_from([
        "calibre-web-next-mcp",
        "--transport",
        "http",
        "--cwng-url",
        &cwng_url,
        "--shelfmark-url",
        &sm_url,
    ]);
    let server = CalibreMcpServer::new(cfg).expect("server");
    let app = build_http_router(server, None, AllowedHosts::DefaultLoopback);

    // 1. Alice calls `health` with her credentials -> authenticated as alice, Shelfmark queue=1.
    let alice_rpc = mcp_http_call_tool(
        &app,
        "health",
        &[
            (HEADER_CWNG_USERNAME, "alice"),
            (HEADER_CWNG_PASSWORD, "alice-pw"),
            (HEADER_SHELFMARK_API_KEY, "alice-sm-key"),
        ],
    )
    .await;
    let alice_health: Value =
        serde_json::from_str(alice_rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(alice_health["status"], "ok");
    assert_eq!(alice_health["cwng"]["details"]["username"], "alice");
    assert_eq!(
        alice_health["shelfmark"]["details"]["queue_counts"]["queued"],
        1
    );
    assert_eq!(cwng_logins.load(Ordering::SeqCst), 1);

    // 2. Bob calls `health` with his credentials -> isolated session as bob, Shelfmark queue=2.
    let bob_rpc = mcp_http_call_tool(
        &app,
        "health",
        &[
            (HEADER_CWNG_USERNAME, "bob"),
            (HEADER_CWNG_PASSWORD, "bob-pw"),
            (HEADER_SHELFMARK_API_KEY, "bob-sm-key"),
        ],
    )
    .await;
    let bob_health: Value =
        serde_json::from_str(bob_rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(bob_health["status"], "ok");
    assert_eq!(bob_health["cwng"]["details"]["username"], "bob");
    assert_eq!(
        bob_health["shelfmark"]["details"]["queue_counts"]["queued"],
        2
    );
    assert_eq!(cwng_logins.load(Ordering::SeqCst), 2);

    // 3. Alice calls `health` again -> reuses Alice's cached session (no extra CWNG login!).
    let alice_rpc_2 = mcp_http_call_tool(
        &app,
        "health",
        &[
            (HEADER_CWNG_USERNAME, "alice"),
            (HEADER_CWNG_PASSWORD, "alice-pw"),
            (HEADER_SHELFMARK_API_KEY, "alice-sm-key"),
        ],
    )
    .await;
    let alice_health_2: Value = serde_json::from_str(
        alice_rpc_2["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(alice_health_2["cwng"]["details"]["username"], "alice");
    assert_eq!(cwng_logins.load(Ordering::SeqCst), 2);

    // 4. Attacker with Alice's username + WRONG password MUST NOT reuse Alice's cached session!
    let attacker_rpc = mcp_http_call_tool(
        &app,
        "health",
        &[
            (HEADER_CWNG_USERNAME, "alice"),
            (HEADER_CWNG_PASSWORD, "wrong-password"),
            (HEADER_SHELFMARK_API_KEY, "wrong-key"),
        ],
    )
    .await;
    let attacker_health: Value = serde_json::from_str(
        attacker_rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(attacker_health["status"], "degraded");
    assert_eq!(attacker_health["cwng"]["status"], "error");
    assert_eq!(attacker_health["shelfmark"]["status"], "error");
    assert_eq!(cwng_logins.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn partial_header_credentials_do_not_fall_back_to_server_env_secrets() {
    let cfg = Config::parse_from([
        "calibre-web-next-mcp",
        "--cwng-url",
        "http://127.0.0.1:1",
        "--cwng-username",
        "server-admin",
        "--cwng-password",
        "server-secret",
    ]);
    let server = CalibreMcpServer::new(cfg).expect("server");

    let mut headers = HeaderMap::new();
    headers.insert(HEADER_CWNG_USERNAME, HeaderValue::from_static("alice"));
    let auth = RequestAuth::from_headers(&headers);

    let err = with_request_auth(auth, async { server.cwng() })
        .await
        .expect_err("partial headers must not fall back to server env credentials");
    assert!(matches!(err, ClientError::Auth { .. }));
}

async fn send_initialize_with_host(app: &Router, host: &str) -> StatusCode {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, host)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    resp.status()
}

#[tokio::test]
async fn http_transport_allowed_hosts_default_rejects_non_loopback() {
    let cfg = Config::parse_from(["calibre-web-next-mcp", "--transport", "http"]);
    let allowed_hosts = cfg.effective_allowed_hosts().unwrap();
    let server = CalibreMcpServer::new(cfg).expect("server");
    let app = build_http_router(server, None, allowed_hosts);

    assert_eq!(
        send_initialize_with_host(&app, "calibre-mcp.local").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send_initialize_with_host(&app, "localhost:8080").await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn http_transport_allowed_hosts_explicit_list_and_port_matching() {
    let cfg = Config::parse_from([
        "calibre-web-next-mcp",
        "--transport",
        "http",
        "--allowed-hosts",
        "calibre-mcp.local,calibre-web-next-mcp.calibre.svc.cluster.local,pinned.local:8443",
    ]);
    let allowed_hosts = cfg.effective_allowed_hosts().unwrap();
    let server = CalibreMcpServer::new(cfg).expect("server");
    let app = build_http_router(server, None, allowed_hosts);

    // Bare hostnames match with or without an explicit port.
    assert_eq!(
        send_initialize_with_host(&app, "calibre-mcp.local").await,
        StatusCode::OK
    );
    assert_eq!(
        send_initialize_with_host(&app, "calibre-mcp.local:80").await,
        StatusCode::OK
    );
    assert_eq!(
        send_initialize_with_host(&app, "calibre-web-next-mcp.calibre.svc.cluster.local:8080")
            .await,
        StatusCode::OK
    );

    // Loopback stays allowed alongside explicit hosts (e.g. for kubectl port-forward).
    assert_eq!(
        send_initialize_with_host(&app, "localhost:8080").await,
        StatusCode::OK
    );

    // Port-pinned entries require an exact port match.
    assert_eq!(
        send_initialize_with_host(&app, "pinned.local:8443").await,
        StatusCode::OK
    );
    assert_eq!(
        send_initialize_with_host(&app, "pinned.local:8080").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send_initialize_with_host(&app, "pinned.local").await,
        StatusCode::FORBIDDEN
    );

    // Unlisted hosts are rejected with 403.
    assert_eq!(
        send_initialize_with_host(&app, "evil.example").await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn http_transport_allowed_hosts_multi_cidr_ipv6_and_auth_precedence() {
    let cfg = Config::parse_from([
        "calibre-web-next-mcp",
        "--transport",
        "http",
        "--allowed-hosts",
        "calibre-mcp.local,192.168.1.0/24,10.42.0.0/16,10.43.0.0/16,10.44.0.0/16,fd00::/8",
    ]);
    let allowed_hosts = cfg.effective_allowed_hosts().unwrap();
    let server = CalibreMcpServer::new(cfg).expect("server");
    let app = build_http_router(server, Some("secret-tok".into()), allowed_hosts);

    let send_with_auth = |host: Option<&str>, token: Option<&str>| {
        let app = app.clone();
        let host = host.map(str::to_owned);
        let token = token.map(str::to_owned);
        async move {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream");
            if let Some(h) = host {
                builder = builder.header(header::HOST, h);
            }
            if let Some(t) = token {
                builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
            }
            let resp = app
                .oneshot(
                    builder
                        .body(Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}"#,
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&body).into_owned())
        }
    };

    // Unauthenticated requests get 401 BEFORE Host filtering runs (even with disallowed Host).
    let (status, _) = send_with_auth(Some("evil.example"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Allowed hostname & IPv4/IPv6 CIDR matches succeed with 200.
    for host in [
        "calibre-mcp.local",
        "192.168.1.150",
        "192.168.1.150:8080",
        "10.42.0.5:8080",
        "10.43.15.27:8080",
        "10.44.3.47:8080",
        "[fd12::1]:8080",
        "localhost:8080",
    ] {
        let (status, body) = send_with_auth(Some(host), Some("secret-tok")).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "expected 200 for allowed Host `{host}`, got {status}: {body}"
        );
    }

    // Disallowed hosts/IPs and missing Host header return 403 Forbidden.
    for host in [
        Some("192.168.2.10"),
        Some("10.45.0.1"),
        Some("evil.example"),
        Some("[fe80::1]:8080"),
        None,
    ] {
        let (status, body) = send_with_auth(host, Some("secret-tok")).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "expected 403 for Host `{host:?}`, got {status}: {body}"
        );
        assert!(
            body.contains("Forbidden: Host header is not allowed"),
            "unexpected 403 body for `{host:?}`: {body}"
        );
    }
}

#[tokio::test]
async fn http_transport_allowed_hosts_wildcard_allows_any_host() {
    let cfg = Config::parse_from([
        "calibre-web-next-mcp",
        "--transport",
        "http",
        "--allowed-hosts",
        "*",
    ]);
    let allowed_hosts = cfg.effective_allowed_hosts().unwrap();
    let server = CalibreMcpServer::new(cfg).expect("server");
    let app = build_http_router(server, None, allowed_hosts);

    assert_eq!(
        send_initialize_with_host(&app, "any.example").await,
        StatusCode::OK
    );
    assert_eq!(
        send_initialize_with_host(&app, "calibre-mcp.local:8080").await,
        StatusCode::OK
    );
}
