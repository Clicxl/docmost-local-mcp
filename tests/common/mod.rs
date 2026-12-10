//! Shared test seam: real MCP `call_tool` requests to `DocmostMcpServer` over an in-memory
//! transport, pointed at a mock Docmost with a pre-seeded session.
//!
//! A test registers canned responses with `mock.on(path, status, json)` and reads what the
//! mock received with `mock.requests_to(path)`. No harness internals need editing.
#![allow(dead_code)] // each test crate uses a different subset

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header::SET_COOKIE},
    response::{IntoResponse, Response},
};
use docmost_local_mcp::{
    auth::manager::AuthManager,
    docmost_client::DocmostClient,
    server::DocmostMcpServer,
    startup_config::normalize_base_url,
    storage::state_store::StateStore,
    types::{StartupConfig, StoredConfig, StoredCredentials, StoredSession},
};
use rmcp::{
    ClientHandler, RoleClient, ServiceError, ServiceExt,
    model::{CallToolRequestParam, CallToolResult, ClientInfo},
    service::RunningService,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;

#[derive(Debug, Clone, Default)]
pub struct DummyClientHandler;

impl ClientHandler for DummyClientHandler {
    fn get_info(&self) -> ClientInfo {
        ClientInfo::default()
    }
}

/// One request the mock Docmost received.
#[derive(Debug, Clone)]
pub struct CapturedRequest {
    pub path: String,
    pub content_type: String,
    pub body: Bytes,
}

impl CapturedRequest {
    /// The body parsed as JSON (for `application/json` requests).
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("request body is not JSON")
    }

    /// The raw multipart body as lossy UTF-8, enough to assert field names, the uploaded
    /// file name and its text.
    pub fn multipart_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

type Canned = (StatusCode, Value);

/// Responses queued for one path, plus the last one served (reused once the queue drains).
#[derive(Default)]
struct Route {
    queue: VecDeque<Canned>,
    last: Option<Canned>,
}

/// A mock Docmost: records every request and answers from a per-path response queue.
#[derive(Clone, Default)]
pub struct MockDocmost {
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    routes: Arc<Mutex<HashMap<String, Route>>>,
}

impl MockDocmost {
    /// Queue a canned response for `path`. Responses are served in order; once the queue
    /// drains the last one served is reused, so `on(p, 401, ..)` then `on(p, 200, ..)` gives
    /// 401 once and 200 forever after. A path with no `on` call gets a built-in default:
    /// login and version succeed, anything else is 404 `{"message":"no mock route"}`. Calling
    /// `on` for `/api/auth/login` or `/api/version` therefore overrides those defaults.
    pub fn on(&self, path: &str, status: u16, body: Value) {
        let status = StatusCode::from_u16(status).expect("valid status");
        self.routes
            .lock()
            .unwrap()
            .entry(path.to_string())
            .or_default()
            .queue
            .push_back((status, body));
    }

    /// Every request received, oldest first.
    pub fn requests(&self) -> Vec<CapturedRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// Every request received for `path`, oldest first.
    pub fn requests_to(&self, path: &str) -> Vec<CapturedRequest> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.path == path)
            .cloned()
            .collect()
    }

    fn next_response(&self, path: &str) -> Canned {
        let mut routes = self.routes.lock().unwrap();
        if let Some(route) = routes.get_mut(path) {
            if let Some(next) = route.queue.pop_front() {
                route.last = Some(next);
            }
            if let Some(served) = &route.last {
                return served.clone();
            }
        }
        match path {
            "/api/auth/login" => (
                StatusCode::OK,
                json!({ "data": { "userId": "user-1" }, "success": true }),
            ),
            "/api/version" => (
                StatusCode::OK,
                json!({ "data": { "currentVersion": "0.98.1" }, "success": true }),
            ),
            _ => (StatusCode::NOT_FOUND, json!({ "message": "no mock route" })),
        }
    }
}

async fn fallback(State(mock): State<MockDocmost>, request: Request) -> Response {
    let path = request.uri().path().to_string();
    let content_type = request
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .expect("read request body");
    mock.requests.lock().unwrap().push(CapturedRequest {
        path: path.clone(),
        content_type,
        body,
    });

    let (status, body) = mock.next_response(&path);
    let mut response = (status, axum::Json(body)).into_response();
    // The real login contract: the auth token comes back in a Set-Cookie header.
    if path == "/api/auth/login" && status.is_success() {
        response.headers_mut().insert(
            SET_COOKIE,
            HeaderValue::from_static("authToken=reauth-token-123; Path=/; HttpOnly"),
        );
    }
    response
}

/// Extension so tests can read a tool result's text without unpacking `content`.
pub trait CallToolResultExt {
    fn text(&self) -> String;
}

impl CallToolResultExt for CallToolResult {
    fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|content| content.raw.as_text().map(|text| text.text.as_str()))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub struct Harness {
    pub mock: MockDocmost,
    pub client: RunningService<RoleClient, DummyClientHandler>,
    _temp: TempDir,
}

impl Harness {
    /// Call an MCP tool; panics on a protocol-level error (use `try_call` to assert those).
    pub async fn call(&self, name: &str, args: Value) -> CallToolResult {
        self.try_call(name, args)
            .await
            .unwrap_or_else(|error| panic!("call_tool {name} failed: {error}"))
    }

    pub async fn try_call(&self, name: &str, args: Value) -> Result<CallToolResult, ServiceError> {
        self.client
            .call_tool(CallToolRequestParam {
                name: name.to_string().into(),
                arguments: args.as_object().cloned(),
            })
            .await
    }
}

/// Start a mock Docmost and an MCP server wired to it with a seeded session and saved
/// credentials (so a 401 recovers headlessly via the mock login), and connect a client.
pub async fn spawn_harness() -> Harness {
    // Safety: set before any thread reads it; every test sets the same value.
    unsafe {
        std::env::set_var("DOCMOST_DISABLE_KEYRING", "1");
    }

    let mock = MockDocmost::default();

    let app = Router::new().fallback(fallback).with_state(mock.clone());
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base_url = normalize_base_url(&format!("http://{address}"));

    let temp = TempDir::new().unwrap();
    let store = StateStore::new(Some(temp.path().to_path_buf())).unwrap();
    store
        .write_config(&StoredConfig {
            base_url: base_url.clone(),
            email: "jane@example.com".to_string(),
            last_authenticated_at: "2026-03-12T00:00:00.000Z".to_string(),
        })
        .await
        .unwrap();
    store
        .write_session(&StoredSession {
            token: "seed-token".to_string(),
            expires_at: None, // no expiry => never treated as expiring
            saved_at: "2026-03-12T00:00:00.000Z".to_string(),
        })
        .await
        .unwrap();
    store
        .write_credentials(&StoredCredentials {
            email: "jane@example.com".to_string(),
            password: "secret".to_string(),
        })
        .await
        .unwrap();

    let auth_manager = AuthManager::new(
        StartupConfig {
            base_url: Some(base_url),
        },
        Some(temp.path().to_path_buf()),
    )
    .unwrap();
    let server = DocmostMcpServer::with_client(DocmostClient::new(auth_manager));

    let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        server
            .serve(server_transport)
            .await
            .expect("serve")
            .waiting()
            .await
            .ok();
    });
    let client = DummyClientHandler
        .serve(client_transport)
        .await
        .expect("connect client");

    Harness {
        mock,
        client,
        _temp: temp,
    }
}
