//! HTTP API 集成测试：安全面（令牌 / 跨站防护）与 CRUD + 生命周期全流程

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use noterm_engine::{Engine, ProjectConfig, RestartPolicy};
use noterm_server::build_router;
use serde_json::{Value, json};
use tower::ServiceExt; // oneshot

const TOKEN: &str = "test-token";

fn app() -> Router {
    build_router(std::sync::Arc::new(Engine::new(None)), TOKEN.to_string())
}

async fn call(
    method: &str,
    uri: &str,
    token: Option<&str>,
    origin: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call_on(&app(), method, uri, token, origin, body).await
}

async fn call_on(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    origin: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("x-noterm-token", t);
    }
    if let Some(o) = origin {
        builder = builder.header("origin", o);
    }
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

#[tokio::test]
async fn missing_token_is_unauthorized() {
    let (status, body) = call("GET", "/api/projects", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["ok"], json!(false));
    assert_eq!(body["error"]["code"], json!("unauthorized"));
}

#[tokio::test]
async fn wrong_token_is_unauthorized() {
    let (status, _) = call("GET", "/api/projects", Some("nope"), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn token_in_url_is_ignored() {
    // 令牌走 URL 参数无效：仍按缺失令牌处理（防 cookie/URL 泄露面）
    let (status, _) = call(
        "GET",
        "/api/projects?x-noterm-token=test-token",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn cross_site_origin_is_forbidden() {
    let (status, body) = call(
        "GET",
        "/api/projects",
        Some(TOKEN),
        Some("https://evil.example"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], json!("cross_site_origin"));
}

#[tokio::test]
async fn origin_prefix_lookalike_is_forbidden() {
    // 前缀伪装：http://localhost:1420.evil.com 不得命中白名单前缀匹配
    let (status, _) = call(
        "GET",
        "/api/projects",
        Some(TOKEN),
        Some("http://localhost:1420.evil.com"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn gui_shell_origin_is_allowed() {
    let (status, _) = call(
        "GET",
        "/api/projects",
        Some(TOKEN),
        Some("tauri://localhost"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn project_crud_and_lifecycle_roundtrip() {
    // 全程复用同一 Engine 实例（对应生产语义：单一状态权威源）
    let shared = app();

    // add
    let (status, body) = call_on(
        &shared,
        "POST",
        "/api/projects",
        Some(TOKEN),
        None,
        Some(json!({
            "name": "demo",
            "path": "/tmp",
            "command": "sleep 30",
            "env": {"A": "B"},
            "url": "http://localhost:3000"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "add body: {body}");
    let id = body["data"]["id"].as_str().unwrap().to_string();
    assert!(!id.is_empty());

    // list 包含新项目，且带访问入口解析所需的 url
    let (status, body) = call_on(&shared, "GET", "/api/projects", Some(TOKEN), None, None).await;
    assert_eq!(status, StatusCode::OK);
    let projects = body["data"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["config"]["url"], json!("http://localhost:3000"));
    assert_eq!(projects[0]["state"]["status"], json!("stopped"));

    // update（路径 id 权威）
    let (status, body) = call_on(
        &shared,
        "PUT",
        &format!("/api/projects/{id}"),
        Some(TOKEN),
        None,
        Some(json!({"id": "forged", "name": "demo-2", "path": "/tmp", "command": "sleep 30"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "update body: {body}");
    let (_, body) = call_on(&shared, "GET", "/api/projects", Some(TOKEN), None, None).await;
    assert_eq!(body["data"][0]["config"]["name"], json!("demo-2"));
    assert_eq!(body["data"][0]["config"]["id"], json!(id));

    // start → running（真实子进程）；未知 id → 404
    let (status, body) = call_on(
        &shared,
        "POST",
        &format!("/api/projects/{id}/start"),
        Some(TOKEN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "start body: {body}");
    assert_eq!(body["data"]["status"], json!("running"));

    let (status, body) = call_on(
        &shared,
        "POST",
        "/api/projects/nope/start",
        Some(TOKEN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], json!("not_found"));

    // logs 可拉取（至少含启动命令回显行）
    let (status, body) = call_on(
        &shared,
        "GET",
        &format!("/api/projects/{id}/logs?n=50"),
        Some(TOKEN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body["data"].as_array().unwrap().is_empty());

    // stop → stopped
    let (status, body) = call_on(
        &shared,
        "POST",
        &format!("/api/projects/{id}/stop"),
        Some(TOKEN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "stop body: {body}");
    assert_eq!(body["data"]["status"], json!("stopped"));

    // delete → 列表为空；再删 → 404
    let (status, _) = call_on(
        &shared,
        "DELETE",
        &format!("/api/projects/{id}"),
        Some(TOKEN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call_on(
        &shared,
        "DELETE",
        &format!("/api/projects/{id}"),
        Some(TOKEN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = call_on(&shared, "GET", "/api/projects", Some(TOKEN), None, None).await;
    assert_eq!(body["data"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn invalid_body_returns_unified_error() {
    let (status, body) = call(
        "POST",
        "/api/projects",
        Some(TOKEN),
        None,
        Some(json!({"name": "缺 path 和 command"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["ok"], json!(false));
    assert_eq!(body["error"]["code"], json!("invalid_body"));
}

#[tokio::test]
async fn duplicate_id_returns_conflict() {
    // 复用同一 Engine 实例（call 会每次新建 app，撞不出 id 冲突）
    let shared = app();
    let body = json!({
        "id": "dup",
        "name": "demo",
        "path": "/tmp",
        "command": "true"
    });
    let (status, _) = call_on(
        &shared,
        "POST",
        "/api/projects",
        Some(TOKEN),
        None,
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // 撞 id 是冲突（409）而不是"不存在"（404）——后者会误导调用方排查方向
    let (status, body) = call_on(
        &shared,
        "POST",
        "/api/projects",
        Some(TOKEN),
        None,
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], json!("id_exists"));
}

/// 引擎层校验兜底：非法 id（路径逃逸形式）与空名在 API 层直接 400
#[tokio::test]
async fn invalid_id_and_empty_name_are_rejected() {
    let (status, _) = call(
        "POST",
        "/api/projects",
        Some(TOKEN),
        None,
        Some(json!({
            "id": "../evil",
            "name": "x",
            "path": "/tmp",
            "command": "true"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = call(
        "POST",
        "/api/projects",
        Some(TOKEN),
        None,
        Some(json!({ "name": "  ", "path": "/tmp", "command": "true" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn status_reports_engine_info() {
    let (status, body) = call("GET", "/api/status", Some(TOKEN), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["data"]["engine"]
            .as_str()
            .unwrap()
            .contains("noterm-engine")
    );
}

// ---------- WebSocket 推送（裸 TCP 握手，不引入 WS 客户端依赖） ----------

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

async fn spawn_server() -> (u16, std::sync::Arc<Engine>) {
    let engine = std::sync::Arc::new(Engine::new(None));
    let router = build_router(std::sync::Arc::clone(&engine), TOKEN.to_string());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (port, engine)
}

async fn ws_handshake(port: u16, token: Option<&str>) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let token_line = token
        .map(|t| format!("x-noterm-token: {t}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "GET /api/ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{token_line}\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    stream
}

/// 读 HTTP 响应头（读到 \r\n\r\n 为止）
async fn read_response_head(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte).await.unwrap();
        assert!(n > 0, "连接被对端关闭");
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8(buf).unwrap()
}

/// 读一帧服务端文本帧（服务端→客户端不掩码；处理 126 两字节扩展长度；
/// 控制帧如 keepalive ping 读掉后继续等下一个文本帧）
async fn read_text_frame(stream: &mut TcpStream) -> String {
    loop {
        let mut header = [0u8; 2];
        stream.read_exact(&mut header).await.unwrap();
        let len7 = (header[1] & 0x7f) as usize;
        let len = if len7 < 126 {
            len7
        } else {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).await.unwrap();
            u16::from_be_bytes(ext) as usize
        };
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).await.unwrap();
        if header[0] & 0x0f == 0x1 {
            return String::from_utf8(payload).unwrap();
        }
    }
}

#[tokio::test]
async fn ws_handshake_without_token_is_rejected() {
    let (port, _engine) = spawn_server().await;
    let mut stream = ws_handshake(port, None).await;
    let head = read_response_head(&mut stream).await;
    assert!(head.contains("401"), "应拒绝无令牌握手，实际: {head}");
}

#[tokio::test]
async fn ws_pushes_snapshot_events_and_logs() {
    let (port, engine) = spawn_server().await;
    let mut ws = ws_handshake(port, Some(TOKEN)).await;
    let head = read_response_head(&mut ws).await;
    assert!(head.contains("101"), "应完成升级，实际: {head}");

    // 首帧：当前全量快照
    let first = read_text_frame(&mut ws).await;
    let v: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(v["type"], "snapshot");
    assert!(v["payload"].is_array());

    // 经同一 Engine 实例（HTTP API 底层同源）启动真实进程，应推送事件与日志
    let id = engine
        .add_project(ProjectConfig {
            id: String::new(),
            name: "ws-demo".into(),
            note: None,
            path: "/tmp".into(),
            command: "sleep 5".into(),
            env: Default::default(),
            url: None,
            url_auto: false,
            no_ui: false,
            restart: RestartPolicy::Never,
            tags: Vec::new(),
            stacks: Vec::new(),
        })
        .await
        .unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    let mut saw_event = false;
    let mut saw_log = false;
    for _ in 0..20 {
        let frame = tokio::time::timeout(Duration::from_secs(2), read_text_frame(&mut ws)).await;
        let Ok(frame) = frame else { break };
        let v: Value = serde_json::from_str(&frame).unwrap_or(Value::Null);
        match v["type"].as_str() {
            Some("service-event") => saw_event = true,
            Some("service-log") => saw_log = true,
            _ => {}
        }
        if saw_event && saw_log {
            break;
        }
    }
    assert!(saw_event, "应收到状态变更推送");
    assert!(saw_log, "应收到日志行推送");

    // 收尾：停掉子进程避免泄漏
    let _ = engine.stop(&id, noterm_engine::Actor::Gui).await;
}

/// 回归 P1-3：快照与订阅之间的窗口内事件不得丢失。
/// 握手一完成（服务端即将发送快照、旧代码此时尚未订阅）立刻触发状态变更，
/// 断言快照之后仍能收到该事件——先订阅后快照的顺序保证事件必达，
/// 客户端按 seq 去重即可。
#[tokio::test]
async fn ws_event_during_snapshot_window_is_not_lost() {
    let (port, engine) = spawn_server().await;
    let mut ws = ws_handshake(port, Some(TOKEN)).await;
    let head = read_response_head(&mut ws).await;
    assert!(head.contains("101"), "应完成升级，实际: {head}");

    // 不读快照，先触发变更：抢占"快照已发、订阅未建"的旧窗口
    let id = engine
        .add_project(ProjectConfig {
            id: String::new(),
            name: "ws-window".into(),
            note: None,
            path: "/tmp".into(),
            command: "sleep 5".into(),
            env: Default::default(),
            url: None,
            url_auto: false,
            no_ui: false,
            restart: RestartPolicy::Never,
            tags: Vec::new(),
            stacks: Vec::new(),
        })
        .await
        .unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    let mut saw_snapshot = false;
    let mut saw_project_event = false;
    for _ in 0..20 {
        let frame = tokio::time::timeout(Duration::from_secs(2), read_text_frame(&mut ws)).await;
        let Ok(frame) = frame else { break };
        let v: Value = serde_json::from_str(&frame).unwrap_or(Value::Null);
        match v["type"].as_str() {
            Some("snapshot") => saw_snapshot = true,
            Some("service-event") if v["payload"]["project_id"] == id.as_str() => {
                saw_project_event = true;
            }
            _ => {}
        }
        if saw_snapshot && saw_project_event {
            break;
        }
    }
    assert!(saw_snapshot, "首帧应为快照");
    assert!(
        saw_project_event,
        "快照窗口内触发的状态变更必须仍被推送（先订阅后快照）"
    );

    let _ = engine.stop(&id, noterm_engine::Actor::Gui).await;
}

async fn next_snapshot(ws: &mut TcpStream) -> Value {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let value: Value = serde_json::from_str(&read_text_frame(ws).await).unwrap();
            if value["type"] == "snapshot" {
                return value["payload"].clone();
            }
        }
    })
    .await
    .expect("未收到配置快照")
}

#[tokio::test]
async fn ws_tracks_http_project_crud_without_starting_services() {
    let (port, engine) = spawn_server().await;
    let router = build_router(engine, TOKEN.into());
    let mut ws = ws_handshake(port, Some(TOKEN)).await;
    assert!(read_response_head(&mut ws).await.contains("101"));
    assert_eq!(next_snapshot(&mut ws).await, json!([]));
    let config = json!({"id":"external-project", "name":"original", "path":"/", "command":"true"});
    let (status, _) = call_on(
        &router,
        "POST",
        "/api/projects",
        Some(TOKEN),
        None,
        Some(config.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        next_snapshot(&mut ws).await[0]["config"]["name"],
        "original"
    );
    let mut updated = config;
    updated["name"] = json!("renamed");
    let (status, _) = call_on(
        &router,
        "PUT",
        "/api/projects/external-project",
        Some(TOKEN),
        None,
        Some(updated),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(next_snapshot(&mut ws).await[0]["config"]["name"], "renamed");
    let (status, _) = call_on(
        &router,
        "DELETE",
        "/api/projects/external-project",
        Some(TOKEN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(next_snapshot(&mut ws).await, json!([]));
}

#[tokio::test]
async fn ws_heartbeat_pong_and_client_ping_keep_stream_alive() {
    let (port, engine) = spawn_server().await;
    let mut ws = ws_handshake(port, Some(TOKEN)).await;
    assert!(read_response_head(&mut ws).await.contains("101"));
    next_snapshot(&mut ws).await;
    // 等待服务端实际的 30s 心跳，随后回复合法、带掩码的空 Pong。
    let mut ping = [0u8; 2];
    tokio::time::timeout(Duration::from_secs(35), ws.read_exact(&mut ping))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ping, [0x89, 0]);
    ws.write_all(&[0x8a, 0x80, 1, 2, 3, 4]).await.unwrap();
    // 客户端 Ping 也应收到 Pong，连接随后仍可接收配置变化。
    ws.write_all(&[0x89, 0x80, 1, 2, 3, 4]).await.unwrap();
    let mut pong = [0u8; 2];
    tokio::time::timeout(Duration::from_secs(3), ws.read_exact(&mut pong))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pong, [0x8a, 0]);
    let config: ProjectConfig =
        serde_json::from_value(json!({"name":"after-heartbeat", "path":"/", "command":"true"}))
            .unwrap();
    engine.add_project(config).await.unwrap();
    assert_eq!(
        next_snapshot(&mut ws).await[0]["config"]["name"],
        "after-heartbeat"
    );
}
