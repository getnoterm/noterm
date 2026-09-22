//! CLI 域集成测试：端点安全面、安装上报闭环、注册表适配器（本地桩，不打真网）。

use std::sync::Arc;

use axum::{Router, routing::get};
use noterm_engine::{CliSource, Engine};
use noterm_server::{build_router, check_latest_once, cli_registry::Registry};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "test-token";

fn app() -> Router {
    build_router(Arc::new(Engine::new(None)), TOKEN.to_string())
}

/// 在同一个 app 实例上调用（有状态流程：上报 → 查询须共享引擎）
async fn call_on(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (axum::http::StatusCode, Value) {
    let mut builder = axum::http::Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("x-noterm-token", t);
    }
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(axum::body::Body::from(
            body.map(|v| v.to_string()).unwrap_or_default(),
        ))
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

async fn call(
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (axum::http::StatusCode, Value) {
    call_on(&app(), method, uri, token, body).await
}

/// 三源合一的注册表桩（真实监听端口；不打外网）
async fn spawn_registry_stub() -> String {
    async fn npm_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        axum::Json(json!({ "version": "9.9.9" }))
    }
    async fn crates_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        axum::Json(json!({ "crate": { "max_stable_version": "1.2.3" } }))
    }
    async fn brew_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        axum::Json(json!({ "versions": { "stable": "4.5.6" } }))
    }
    let app = Router::new()
        .route("/npm/{pkg}/latest", get(npm_latest))
        .route("/crates/{pkg}", get(crates_latest))
        .route("/brew/{pkg}", get(brew_latest));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn cli_requires_token() {
    let (status, body) = call("GET", "/api/cli", None, None).await;
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], json!("unauthorized"));
}

#[tokio::test]
async fn install_report_creates_agent_attribution() {
    // 上报 → 清单立即可见（MCP 闭环；同一 app 实例共享引擎）
    let shared = app();
    let (status, body) = call_on(
        &shared,
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({
            "name": "newcli",
            "package": "newcli",
            "version": "0.1.0",
            "agent": "Claude Code"
        })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["data"]["recorded"], json!(true));
    assert_eq!(body["data"]["attribution"]["kind"], json!("agent"));
    assert_eq!(body["data"]["attribution"]["agent"], json!("Claude Code"));

    let (status, list) = call_on(&shared, "GET", "/api/cli", Some(TOKEN), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let tools = list["data"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["tool"]["name"], json!("newcli"));
    assert_eq!(tools[0]["tool"]["version"], json!("0.1.0"));
    assert_eq!(tools[0]["tool"]["attribution"]["kind"], json!("agent"));
    // 刚上报（installed_at = now）→ 未检查（状态只回答版本问题）
    assert_eq!(tools[0]["status"], json!("not_checked"));
}

#[tokio::test]
async fn install_report_validates_name() {
    let (status, body) = call(
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({ "name": "  " })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], json!("invalid_input"));
}

#[tokio::test]
async fn registry_adapters_query_stub() {
    let base = spawn_registry_stub().await;
    let registry = Registry::with_bases(
        format!("{base}/npm"),
        format!("{base}/crates"),
        format!("{base}/brew"),
    );
    let npm = registry
        .fetch_latest(CliSource::Npm, &["foo".to_string()])
        .await;
    assert_eq!(npm.get("foo").unwrap().as_deref(), Some("9.9.9"));
    let cargo = registry
        .fetch_latest(CliSource::Cargo, &["bar".to_string()])
        .await;
    assert_eq!(cargo.get("bar").unwrap().as_deref(), Some("1.2.3"));
    let brew = registry
        .fetch_latest(CliSource::Homebrew, &["gh".to_string()])
        .await;
    assert_eq!(brew.get("gh").unwrap().as_deref(), Some("4.5.6"));
    // 无注册表的来源整批 None（诚实：查不到就是查不到）
    let plain = registry
        .fetch_latest(CliSource::Standalone, &["dws".to_string()])
        .await;
    assert!(plain.get("dws").unwrap().is_none());
}

#[tokio::test]
async fn check_updates_accepts_optional_keys_body() {
    // 无 body（旧调用方/MCP）与带 keys（单工具检查）都接受；
    // 实际网络查询是 spawn 的后台任务，不阻塞响应
    let (status, body) = call("POST", "/api/cli/check-updates", Some(TOKEN), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["data"]["started"], json!(true));

    let (status, body) = call(
        "POST",
        "/api/cli/check-updates",
        Some(TOKEN),
        Some(json!({ "keys": ["npm:demo:demo"] })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["data"]["started"], json!(true));
}

#[tokio::test]
async fn check_latest_once_skips_unknown_source_and_set_latest_drives_status() {
    // 上报存根来源未知 → check_latest_once 不猜源，latest 保持未检查
    let engine = Arc::new(Engine::new(None));
    let base = spawn_registry_stub().await;
    let registry = Arc::new(Registry::with_bases(
        format!("{base}/npm"),
        format!("{base}/crates"),
        format!("{base}/brew"),
    ));
    engine.report_cli_install("x", Some("x"), Some("1.0.0"), "T");
    check_latest_once(&engine, &registry, None).await;
    let snap = engine.cli_snapshot();
    assert_eq!(snap.tools[0].tool.latest, None);
    assert_eq!(snap.tools[0].status, noterm_engine::CliStatus::NotChecked);

    // server 查回后的"告知"入口：写 latest → 状态翻为有新版本（引擎单点判定）
    let key = snap.tools[0].tool.key.clone();
    engine.set_cli_latest([(key, Some("2.0.0".to_string()))].into());
    let snap2 = engine.cli_snapshot();
    assert_eq!(snap2.tools[0].tool.latest.as_deref(), Some("2.0.0"));
    assert_eq!(
        snap2.tools[0].status,
        noterm_engine::CliStatus::UpdateAvailable
    );
}
