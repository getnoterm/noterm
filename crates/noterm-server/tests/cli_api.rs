//! CLI 域集成测试：端点安全面、安装上报闭环、注册表适配器（本地桩，不打真网）。

use std::sync::Arc;

use axum::{Router, routing::get};
use noterm_engine::{Engine, VersionSource};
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
        // 完整 registry doc 形状（P1 循环 B 起 latest 走 dist-tags、time 供版本历史）
        axum::Json(json!({
            "dist-tags": { "latest": "9.9.9" },
            "description": "demo tool",
            "license": "MIT",
            "time": {
                "created": "2020-01-01T00:00:00.000Z",
                "9.9.8": "2026-09-01T00:00:00.000Z",
                "9.9.9": "2026-09-20T00:00:00.000Z",
                "modified": "2026-09-20T00:00:00.000Z"
            }
        }))
    }
    async fn crates_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        axum::Json(json!({
            "crate": { "max_stable_version": "1.2.3", "description": "a crate", "license": "Apache-2.0" },
            "versions": [
                { "num": "1.1.0", "created_at": "2026-08-01T00:00:00.000Z" },
                { "num": "1.2.3", "created_at": "2026-09-10T00:00:00.000Z" }
            ]
        }))
    }
    async fn brew_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        axum::Json(
            json!({ "versions": { "stable": "4.5.6" }, "desc": "a formula", "license": "MIT" }),
        )
    }
    async fn cask_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        // 逗号重打包序号形态（musescore 真例）
        axum::Json(json!({ "version": "4.8.0.123,4.8.0" }))
    }
    let app = Router::new()
        .route("/npm/{pkg}", get(npm_latest))
        .route("/crates/{pkg}", get(crates_latest))
        .route("/formula/{pkg}", get(brew_latest))
        .route("/cask/{pkg}", get(cask_latest));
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
    // 刚上报（installed_at = now）→ 无更新源（unknown），无状态可陈述
    assert_eq!(tools[0]["status"], Value::Null);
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
        format!("{base}/formula"),
    );
    // 分派键是版本来源（与安装来源解耦）：npm/pnpm/bun/npx 都走 NpmRegistry；
    // 适配器一并解析简介/License（Agents 模块 P0），字段形态见各端真实应答
    let npm = registry
        .fetch_latest(&VersionSource::NpmRegistry, &["foo".to_string()])
        .await;
    let npm_meta = npm.get("foo").cloned().flatten().unwrap();
    assert_eq!(npm_meta.version, "9.9.9");
    assert_eq!(npm_meta.description.as_deref(), Some("demo tool"));
    assert_eq!(npm_meta.license.as_deref(), Some("MIT"));
    // 版本历史（P1 循环 B）：time 对象 → 排除元键、时间倒序
    let hist = npm_meta.history.expect("npm doc 带 time → 有历史");
    assert_eq!(hist.len(), 2);
    assert_eq!(hist[0].version, "9.9.9");
    assert_eq!(hist[1].version, "9.9.8");
    assert!(hist[0].iso_time.starts_with("2026-09-20"));
    let cargo = registry
        .fetch_latest(&VersionSource::CratesIo, &["bar".to_string()])
        .await;
    let cargo_meta = cargo.get("bar").cloned().flatten().unwrap();
    assert_eq!(cargo_meta.version, "1.2.3");
    assert_eq!(cargo_meta.description.as_deref(), Some("a crate"));
    assert_eq!(cargo_meta.license.as_deref(), Some("Apache-2.0"));
    let hist = cargo_meta.history.expect("crates versions 数组 → 有历史");
    assert_eq!(hist[0].version, "1.2.3", "created_at 倒序");
    assert_eq!(hist[1].version, "1.1.0");
    let brew = registry
        .fetch_latest(&VersionSource::BrewApi, &["gh".to_string()])
        .await;
    let brew_meta = brew.get("gh").cloned().flatten().unwrap();
    assert_eq!(brew_meta.version, "4.5.6");
    assert_eq!(brew_meta.description.as_deref(), Some("a formula"));
    assert_eq!(brew_meta.license.as_deref(), Some("MIT"));
    // 降级表：brew formula/cask API 无逐版发布时间 → history 恒 None
    //（前端不渲染时间线——不拿安装时间冒充发布时间）
    assert_eq!(brew_meta.history, None);
    // cask 走姊妹端点，逗号重打包序号归一（与扫描侧同口径）；cask API 无
    // desc/license 字段 → None（引擎侧保旧值）
    let cask = registry
        .fetch_latest(&VersionSource::BrewCaskApi, &["musescore".to_string()])
        .await;
    let cask_meta = cask.get("musescore").cloned().flatten().unwrap();
    assert_eq!(cask_meta.version, "4.8.0.123");
    assert_eq!(cask_meta.description, None);
    assert_eq!(cask_meta.license, None);
    assert_eq!(cask_meta.history, None, "cask 无逐版时间，诚实降级");
    // 无版本来源的工具（standalone 无仓库地址）在引擎侧 version_source 就
    // 是 None，根本不会进查询分派——"查不到"不发生在注册表层
}

/// GitHub Releases 每版摘要（P2，仅 GitHub 路线）：npm packument 的
/// repository 字段解析出仓库 → 同批补拉 releases → 与 history 版本交集
/// 过滤 → 随 set_cli_meta 按 version 匹配写进时间线条目。降级矩阵：
/// 限流（403）/无 release（404）/非 GitHub 仓库（cnb）→ 摘要缺席，但
/// latest/history 的确定性答案不受累。
#[tokio::test]
async fn release_notes_flow_from_repository_field_to_history() {
    use axum::response::IntoResponse;

    let app = Router::new()
        .route(
            "/npm/{pkg}",
            get(|axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                let body = match pkg.as_str() {
                    // 对象形态 repository + time 历史（9.9.9/9.9.8 两条）
                    "noted" => json!({
                        "dist-tags": { "latest": "9.9.9" },
                        "repository": { "type": "git", "url": "git+https://github.com/o/notes.git" },
                        "time": {
                            "9.9.9": "2026-09-20T00:00:00.000Z",
                            "9.9.8": "2026-09-01T00:00:00.000Z"
                        }
                    }),
                    // 指向被限流仓库：releases 403 → 摘要缺席，meta 本体照常
                    "limited" => json!({
                        "dist-tags": { "latest": "1.0.0" },
                        "repository": { "type": "git", "url": "https://github.com/o/ratelimited" },
                        "time": { "1.0.0": "2026-09-20T00:00:00.000Z" }
                    }),
                    // 字符串形态 repository 但 host 非 GitHub → 不做摘要
                    "cnbpkg" => json!({
                        "dist-tags": { "latest": "2.0.0" },
                        "repository": "git+https://cnb.cool/o/r.git",
                        "time": { "2.0.0": "2026-09-20T00:00:00.000Z" }
                    }),
                    _ => json!({ "dist-tags": { "latest": "0.0.1" } }),
                };
                axum::Json(body)
            }),
        )
        .route(
            "/repos/{owner}/{repo}/releases",
            get(
                |axum::extract::Path((owner, repo)): axum::extract::Path<(String, String)>| async move {
                    match (owner.as_str(), repo.as_str()) {
                        // 稳定版带 body（首个非空行含 markdown 链接）、prerelease
                        // 跳过、tag 不在 history 的条目按交集丢弃
                        ("o", "notes") => axum::Json(json!([
                            {
                                "tag_name": "v9.9.9",
                                "prerelease": false,
                                "body": "\n- Fix [crash on start](https://example.com/x) when path has spaces\n- More\n"
                            },
                            { "tag_name": "v9.9.8", "prerelease": false, "body": "Stability release" },
                            { "tag_name": "v9.10.0-beta.1", "prerelease": true, "body": "beta" },
                            { "tag_name": "v8.0.0", "prerelease": false, "body": "old, not in history" }
                        ]))
                        .into_response(),
                        // 403 = 限流：摘要缺席（不失败不重试）
                        ("o", "ratelimited") => (
                            axum::http::StatusCode::FORBIDDEN,
                            "rate limited".to_string(),
                        )
                            .into_response(),
                        _ => (axum::http::StatusCode::NOT_FOUND, "nope".to_string()).into_response(),
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(
        Registry::with_bases(
            format!("http://{addr}/npm"),
            format!("http://{addr}/crates"),
            format!("http://{addr}/formula"),
        )
        .with_github_api(format!("http://{addr}")),
    );

    // 适配器层：release_notes 与 history 交集、prerelease/交集外丢弃
    let found = registry
        .fetch_latest(
            &VersionSource::NpmRegistry,
            &[
                "noted".to_string(),
                "limited".to_string(),
                "cnbpkg".to_string(),
            ],
        )
        .await;
    let noted = found.get("noted").cloned().flatten().unwrap();
    assert_eq!(noted.github_repo.as_deref(), Some("o/notes"));
    let notes = noted
        .release_notes
        .expect("有 history 且仓库有 release → 摘要在场");
    assert_eq!(notes.len(), 2, "prerelease 与 history 外的版本被交集过滤");
    assert_eq!(notes[0].version, "9.9.9");
    assert_eq!(
        notes[0].summary,
        "- Fix crash on start when path has spaces"
    );
    assert_eq!(notes[1].version, "9.9.8");

    // 降级矩阵：限流 → 摘要缺席、latest/history 不受累；非 GitHub 仓库 →
    // 无仓库身份（不打 releases）；无 repository 字段的包同样缺席
    let limited = found.get("limited").cloned().flatten().unwrap();
    assert_eq!(limited.version, "1.0.0");
    assert_eq!(limited.release_notes, None, "403 限流 → 摘要缺席");
    assert!(limited.history.is_some(), "latest/history 不受摘要缺席影响");
    let cnb = found.get("cnbpkg").cloned().flatten().unwrap();
    assert_eq!(
        cnb.github_repo, None,
        "非 GitHub 仓库不认（无统一 releases API）"
    );
    assert_eq!(cnb.release_notes, None);

    // 端到端：check_latest_once → 引擎按 version 匹配写进时间线条目
    let engine = Arc::new(Engine::new(None));
    let npm_tool = |key: &str, package: &str| noterm_engine::CliTool {
        key: key.into(),
        name: package.into(),
        path: String::new(),
        source: noterm_engine::CliSource::Npm,
        package: Some(package.into()),
        bins: None,
        version: Some("9.9.8".into()),
        latest: None,
        checked_at_ms: None,
        repository: None,
        install_cmd: None,
        installed_at_ms: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: None,
        license: None,
        version_history: None,
        used_by: None,
        attribution: noterm_engine::Attribution::unknown(),
    };
    engine.seed_cli_tools([npm_tool("npm:noted:noted", "noted")]);
    // 新 Registry 实例：上面第一批里 403 的仓库已把旧实例退避置位，
    // 端到端段要验证的是正常链路（退避语义由上面的降级矩阵断言覆盖）
    let fresh_registry = Arc::new(
        Registry::with_bases(
            format!("http://{addr}/npm"),
            format!("http://{addr}/crates"),
            format!("http://{addr}/formula"),
        )
        .with_github_api(format!("http://{addr}")),
    );
    check_latest_once(&engine, &fresh_registry, None, true).await;
    let snap = engine.cli_snapshot();
    let hist = snap.tools[0]
        .tool
        .version_history
        .as_ref()
        .expect("time 历史 → 时间线在场");
    let by_version = |v: &str| hist.iter().find(|p| p.version == v).unwrap();
    assert_eq!(
        by_version("9.9.9").summary.as_deref(),
        Some("- Fix crash on start when path has spaces"),
        "摘要按 version 匹配写进条目"
    );
    assert_eq!(
        by_version("9.9.8").summary.as_deref(),
        Some("Stability release")
    );
}

/// npm 超大 packument 回退链（2026-09-29 修复回归锁）：完整 doc 超 2MB
/// 上限（typescript ≈15.7MB / vite ≈39MB / @angular/cli ≈3.3MB，
/// registry.npmjs.org 实测量级）→ 二次请求 `GET /<pkg>/latest` 拿
/// latest+简介/License，history=None（诚实降级，不冒充时间线）；/latest
/// 也失败 → 缺席保旧；小包完整 doc 路径不回归
#[tokio::test]
async fn npm_oversized_packument_falls_back_to_latest() {
    use axum::response::{IntoResponse, Response};

    async fn npm_doc(axum::extract::Path(pkg): axum::extract::Path<String>) -> Response {
        match pkg.as_str() {
            // Content-Length 自动 = body 长度：2MB+1 已超 read_body_capped 的
            // 上限（MAX_BODY_BYTES = 2MB），客户端在 Content-Length 检查即放弃
            "huge" | "hugebroken" => vec![b'x'; 2 * 1024 * 1024 + 1].into_response(),
            _ => axum::Json(json!({
                "dist-tags": { "latest": "9.9.9" },
                "description": "small tool",
                "license": "MIT",
                "time": {
                    "9.9.9": "2026-09-20T00:00:00.000Z",
                    "9.9.8": "2026-09-01T00:00:00.000Z"
                }
            }))
            .into_response(),
        }
    }
    async fn npm_latest_doc(axum::extract::Path(pkg): axum::extract::Path<String>) -> Response {
        match pkg.as_str() {
            // 完整 doc 已 200 证明包存在：/latest 5xx 按失败处理（缺席保旧），
            // 不把已知存在的包判成"确认不存在"
            "hugebroken" => (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "boom".to_string(),
            )
                .into_response(),
            _ => axum::Json(json!({
                "version": "5.9.3",
                "description": "TypeScript is a language for application scale JavaScript",
                "license": "Apache-2.0"
            }))
            .into_response(),
        }
    }
    let app = Router::new()
        .route("/npm/{pkg}", get(npm_doc))
        .route("/npm/{pkg}/latest", get(npm_latest_doc));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    );
    let found = registry
        .fetch_latest(
            &VersionSource::NpmRegistry,
            &[
                "huge".to_string(),
                "hugebroken".to_string(),
                "small".to_string(),
            ],
        )
        .await;
    // 超限 → /latest 回退：latest + 简介/License 到手，history 诚实为 None
    let huge = found
        .get("huge")
        .cloned()
        .flatten()
        .expect("超限回退 /latest 拿到确定答案");
    assert_eq!(huge.version, "5.9.3");
    assert_eq!(
        huge.description.as_deref(),
        Some("TypeScript is a language for application scale JavaScript")
    );
    assert_eq!(huge.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(huge.history, None, "/latest 无 time 对象 → 不冒充时间线");
    // 回退通道也失败 → 缺席（上层保旧）
    assert_eq!(found.get("hugebroken"), None, "回退失败缺席保旧");
    // 正常小包：完整 doc 路径不回归（time 历史照常解析）
    let small = found
        .get("small")
        .cloned()
        .flatten()
        .expect("小包走完整 doc 主路径");
    assert_eq!(small.version, "9.9.9");
    assert_eq!(small.description.as_deref(), Some("small tool"));
    assert_eq!(small.history.expect("小包 time 对象照常解析").len(), 2);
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
        format!("{base}/formula"),
    ));
    engine.report_cli_install("x", Some("x"), Some("1.0.0"), "T");
    // force=true（GUI 语义）：无 checked_at 时两态等价；节流路径见下方专项
    check_latest_once(&engine, &registry, None, true).await;
    let snap = engine.cli_snapshot();
    assert_eq!(snap.tools[0].tool.latest, None);
    assert_eq!(snap.tools[0].status, None);

    // server 查回后的"告知"入口：写 latest → 状态翻为有新版本（引擎单点判定）
    let key = snap.tools[0].tool.key.clone();
    engine.set_cli_latest([(key, Some("2.0.0".to_string()))].into());
    let snap2 = engine.cli_snapshot();
    assert_eq!(snap2.tools[0].tool.latest.as_deref(), Some("2.0.0"));
    assert_eq!(
        snap2.tools[0].status,
        Some(noterm_engine::CliStatus::UpdateAvailable)
    );
}

/// TTL 节流：HTTP/agent 入口（force=false）在 checked_at 后 6h 内不重查——
/// GitHub 未认证限流 60 次/时/IP，agent 反复触发批量端点不能每次全量打；
/// GUI 手动检查（force=true，Tauri 命令路径）不受限
#[tokio::test]
async fn check_latest_once_throttles_http_path_within_ttl() {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    let hits = Arc::new(AtomicUsize::new(0));
    let h = Arc::clone(&hits);
    let app = Router::new().route(
        "/npm/{pkg}",
        get(move |_p: axum::extract::Path<String>| {
            let h = Arc::clone(&h);
            async move {
                h.fetch_add(1, AtomicOrdering::SeqCst);
                axum::Json(json!({ "version": "9.9.9" }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/brew"),
    ));

    let engine = Arc::new(Engine::new(None));
    engine.seed_cli_tool(noterm_engine::CliTool {
        key: "npm:a:a".into(),
        name: "a".into(),
        path: String::new(),
        source: noterm_engine::CliSource::Npm,
        package: Some("a".into()),
        bins: None,
        version: Some("1.0.0".into()),
        latest: None,
        checked_at_ms: None,
        repository: None,
        install_cmd: None,
        installed_at_ms: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: None,
        license: None,
        version_history: None,
        used_by: None,
        attribution: noterm_engine::Attribution::unknown(),
    });

    // GUI 语义首查：真打注册表
    check_latest_once(&engine, &registry, None, true).await;
    assert_eq!(hits.load(AtomicOrdering::SeqCst), 1);
    let snap = engine.cli_snapshot();
    assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("9.9.9"));
    let checked_at = snap.tools[0].tool.checked_at_ms.expect("检查后盖时间戳");

    // HTTP 语义重查（刚查过，TTL 内）：跳过——桩计数不涨、时间戳不动
    check_latest_once(&engine, &registry, None, false).await;
    assert_eq!(hits.load(AtomicOrdering::SeqCst), 1, "TTL 内不重复打注册表");
    let snap = engine.cli_snapshot();
    assert_eq!(snap.tools[0].tool.checked_at_ms, Some(checked_at));

    // GUI 语义重查：force 语义必查（时间戳刷新）
    check_latest_once(&engine, &registry, None, true).await;
    assert_eq!(hits.load(AtomicOrdering::SeqCst), 2);
    assert!(
        engine.cli_snapshot().tools[0].tool.checked_at_ms.unwrap() >= checked_at,
        "强制检查刷新时间戳"
    );
}

/// 带自定义 Origin / 原始 body 的请求（现有 call 助手不支持额外 header）
async fn raw_call(
    method: &str,
    uri: &str,
    token: Option<&str>,
    origin: Option<&str>,
    body: &str,
) -> (axum::http::StatusCode, Value) {
    let mut builder = axum::http::Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("x-noterm-token", t);
    }
    if let Some(o) = origin {
        builder = builder.header("origin", o);
    }
    if !body.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = app().clone().oneshot(request).await.unwrap();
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

/// 跨站防护覆盖 CLI 写端点：持有令牌也拦——浏览器会自动带 Origin，
/// 恶意网页拿不到自定义 header 里的令牌，但防的是令牌泄漏后的纵深
#[tokio::test]
async fn install_report_rejects_cross_site_origin() {
    let (status, body) = raw_call(
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some("https://evil.example"),
        r#"{ "name": "newcli" }"#,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], json!("cross_site_origin"));
}

/// 畸形 JSON body → 400 invalid_body（不是 500/裸 422 泄漏）
#[tokio::test]
async fn install_report_malformed_body_rejected() {
    let (status, body) = raw_call(
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        None,
        "{ not json",
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], json!("invalid_body"));
}

/// 上报字段规范化：服务端 trim（空白名拒绝、空白可选字段归 None 不建存根）
#[tokio::test]
async fn install_report_trims_and_caps_fields() {
    let shared = app();
    let (status, _) = call_on(
        &shared,
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({ "name": "  spaced  ", "package": "   ", "agent": "  Bot  " })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let (_, list) = call_on(&shared, "GET", "/api/cli", Some(TOKEN), None).await;
    let tools = list["data"]["tools"].as_array().unwrap();
    assert_eq!(
        tools[0]["tool"]["name"],
        json!("spaced"),
        "name 落库前 trim"
    );
    assert_eq!(
        tools[0]["tool"]["package"],
        Value::Null,
        "空白可选字段归一为 None"
    );
    assert_eq!(
        tools[0]["tool"]["attribution"]["agent"],
        json!("Bot"),
        "agent 落库前 trim"
    );

    // 超长字段拒绝（不截断——截断的包名会认领到错工具）
    let long = "x".repeat(257);
    let (status, body) = call_on(
        &shared,
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({ "name": long })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], json!("invalid_input"));
}

/// registry 层三态语义：200 查到 / 404 确认不存在（None 值进映射）/
/// 5xx 真相未知（缺席）——上层 check_latest_once 据此保旧值
#[tokio::test]
async fn fetch_latest_three_state_semantics() {
    let app = Router::new().route(
        "/npm/{pkg}",
        get(
            |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                match pkg.as_str() {
                    "bad" => (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "boom".to_string(),
                    ),
                    "gone" => (axum::http::StatusCode::NOT_FOUND, "nope".to_string()),
                    _ => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"9.9.9\"}}".to_string(),
                    ),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    );
    let found = registry
        .fetch_latest(
            &VersionSource::NpmRegistry,
            &["good".to_string(), "bad".to_string(), "gone".to_string()],
        )
        .await;
    assert_eq!(
        found.get("good").cloned().flatten().map(|m| m.version),
        Some("9.9.9".to_string())
    );
    assert_eq!(found.get("bad"), None, "5xx 失败缺席");
    assert_eq!(
        found.get("gone"),
        Some(&None),
        "404 是确定性否定，必须以 None 进映射"
    );
}

/// latest 三态语义（P1 回归锁）：200 → 写入新值；5xx（真相未知）→ 旧
/// latest 与旧 checked_at 原样保留（TTL 不拦重查）；404（确认不存在）
/// → 覆盖为 None 且刷新时间戳。一次网络抖动不能把已知最新版抹成"未检查"。
#[tokio::test]
async fn check_latest_failure_preserves_known_latest() {
    fn npm_tool(key: &str, name: &str, package: &str) -> noterm_engine::CliTool {
        noterm_engine::CliTool {
            key: key.into(),
            name: name.into(),
            path: String::new(),
            source: noterm_engine::CliSource::Npm,
            package: Some(package.into()),
            bins: None,
            version: Some("1.0.0".into()),
            latest: None,
            checked_at_ms: None,
            repository: None,
            install_cmd: None,
            installed_at_ms: None,
            cask: false,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
            login_state: None,
            mcp_servers: None,
            description: None,
            license: None,
            version_history: None,
            used_by: None,
            attribution: noterm_engine::Attribution::unknown(),
        }
    }

    let app = Router::new().route(
        "/npm/{pkg}",
        get(
            |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                match pkg.as_str() {
                    "bad" => (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "boom".to_string(),
                    ),
                    "gone" => (axum::http::StatusCode::NOT_FOUND, "nope".to_string()),
                    _ => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"9.9.9\"}}".to_string(),
                    ),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    ));

    let engine = Arc::new(Engine::new(None));
    // 一把进：逐个 seed 会互相清掉（apply_scan 语义是"没扫到的移除"）
    engine.seed_cli_tools([
        npm_tool("npm:good:good", "good", "good"),
        npm_tool("npm:bad:bad", "bad", "bad"),
        npm_tool("npm:gone:gone", "gone", "gone"),
    ]);
    // 预置已知 latest（模拟上一轮成功检查的结果）
    engine.set_cli_latest(
        [
            ("npm:bad:bad".to_string(), Some("1.5.0".to_string())),
            ("npm:gone:gone".to_string(), Some("2.0.0".to_string())),
        ]
        .into(),
    );
    let before = engine.cli_snapshot();
    let bad_before = before
        .tools
        .iter()
        .find(|t| t.tool.key == "npm:bad:bad")
        .unwrap()
        .tool
        .checked_at_ms
        .expect("预置检查应盖时间戳");

    check_latest_once(&engine, &registry, None, true).await;

    let snap = engine.cli_snapshot();
    let by_key = |k: &str| snap.tools.iter().find(|t| t.tool.key == k).unwrap();
    // 200：正常写入
    assert_eq!(
        by_key("npm:good:good").tool.latest.as_deref(),
        Some("9.9.9")
    );
    // 5xx：真相未知 → 旧值原样保留（latest 与 checked_at 都不动）
    assert_eq!(
        by_key("npm:bad:bad").tool.latest.as_deref(),
        Some("1.5.0"),
        "瞬时失败不清已知 latest"
    );
    assert_eq!(
        by_key("npm:bad:bad").tool.checked_at_ms,
        Some(bad_before),
        "失败不盖时间戳——TTL 不会把失败工具拦在重查门外"
    );
    // 404：确认不存在 → 诚实清空并刷新时间戳
    assert_eq!(by_key("npm:gone:gone").tool.latest, None);
    assert!(
        by_key("npm:gone:gone").tool.checked_at_ms.unwrap() >= bad_before,
        "确认不存在刷新时间戳"
    );
}

/// 注册表元数据（简介/License）随版本检查一并写入引擎，且字段缺失/查询
/// 失败都保旧值（Agents 模块 P0：详情页简介行与 License 行的数据链路）
#[tokio::test]
async fn check_latest_once_carries_description_and_license() {
    let app = Router::new().route(
        "/npm/{pkg}",
        get(
            |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                match pkg.as_str() {
                    // 200 但没有 description/license 字段（真实注册表常态：
                    // 无简介的包）→ 引擎侧保旧值
                    "plain" => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"2.0.0\"}}".to_string(),
                    ),
                    _ => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"3.0.0\"},\"description\":\"a tool\",\"license\":\"MIT\"}"
                            .to_string(),
                    ),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    ));

    let engine = Arc::new(Engine::new(None));
    let plain = noterm_engine::CliTool {
        key: "npm:plain:plain".into(),
        name: "plain".into(),
        path: String::new(),
        source: noterm_engine::CliSource::Npm,
        package: Some("plain".into()),
        bins: None,
        version: Some("1.0.0".into()),
        latest: None,
        checked_at_ms: None,
        repository: None,
        install_cmd: None,
        installed_at_ms: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: Some("旧简介".into()),
        license: Some("MIT".into()),
        version_history: None,
        used_by: None,
        attribution: noterm_engine::Attribution::unknown(),
    };
    let mut rich = plain.clone();
    rich.key = "npm:rich:rich".into();
    rich.name = "rich".into();
    rich.package = Some("rich".into());
    rich.description = None;
    rich.license = None;
    engine.seed_cli_tools([plain, rich]);

    check_latest_once(&engine, &registry, None, true).await;

    let snap = engine.cli_snapshot();
    let by_key = |k: &str| snap.tools.iter().find(|t| t.tool.key == k).unwrap();
    // 查到 + 字段齐全：版本与简介/License 全写
    let rich = by_key("npm:rich:rich");
    assert_eq!(rich.tool.latest.as_deref(), Some("3.0.0"));
    assert_eq!(rich.tool.description.as_deref(), Some("a tool"));
    assert_eq!(rich.tool.license.as_deref(), Some("MIT"));
    // 查到但字段缺失：版本照写、简介/License 保旧值
    let plain = by_key("npm:plain:plain");
    assert_eq!(plain.tool.latest.as_deref(), Some("2.0.0"));
    assert_eq!(
        plain.tool.description.as_deref(),
        Some("旧简介"),
        "字段缺失不清已知的简介"
    );
    assert_eq!(plain.tool.license.as_deref(), Some("MIT"));
}

/// 更新来源校验闭环（P1 循环 C）：独立工具经人工层 repo_url 绑定仓库后，
/// 单工具 check 按版本来源分派走 GitHost 通道（GitHub API 桩）。查到 =
/// 绑定有效（latest 写回、状态翻"有新版本"）；绑定到查不到的仓库 =
/// 结果缺席保旧——latest 与 checked_at 都不动，诚实停在「未检查」（前端
/// 仓库格副文案据此解释"绑定后无结果"，不新造错误 UI）。
#[tokio::test]
async fn repo_url_binding_validates_via_githost_check() {
    // GitHub API 桩：o/valid 有 release；其余 404（404 会兜底 ls-remote 打
    // 真网，所以无效绑定不用 GitHub 形，用通用 host git.invalid——RFC 2606
    // 保留域，DNS 必败、离线也稳）。owner/repo 是两段路径，axum 参数不跨
    // 斜杠，得用两个段参数拼回
    let app = Router::new().route(
        "/repos/{owner}/{repo}/releases/latest",
        get(
            |axum::extract::Path((owner, repo)): axum::extract::Path<(String, String)>| async move {
                match (owner.as_str(), repo.as_str()) {
                    ("o", "valid") => (
                        axum::http::StatusCode::OK,
                        "{\"tag_name\":\"v2.0.0\"}".to_string(),
                    ),
                    _ => (axum::http::StatusCode::NOT_FOUND, "nope".to_string()),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(
        Registry::with_bases(
            format!("http://{addr}/npm"),
            format!("http://{addr}/crates"),
            format!("http://{addr}/formula"),
        )
        .with_github_api(format!("http://{addr}")),
    );

    let engine = Arc::new(Engine::new(None));
    let standalone = |key: &str| noterm_engine::CliTool {
        key: key.into(),
        name: "dws".into(),
        path: "/Users/x/.local/bin/dws".into(),
        source: noterm_engine::CliSource::Standalone,
        package: None,
        bins: None,
        version: Some("1.0.0".into()),
        latest: None,
        checked_at_ms: None,
        repository: None,
        install_cmd: None,
        cask: false,
        installed_at_ms: None,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: None,
        license: None,
        version_history: None,
        used_by: None,
        attribution: noterm_engine::Attribution::unknown(),
    };
    engine.seed_cli_tools([standalone("bin:dws:dws"), standalone("bin:bad:bad")]);

    // 绑定前：独立无源 → 不可查、无状态可陈述
    let snap = engine.cli_snapshot();
    assert!(
        !snap
            .tools
            .iter()
            .find(|t| t.tool.key == "bin:dws:dws")
            .unwrap()
            .checkable
    );

    // 人工层绑定（GUI 保存回调的语义：set_user 落地 repo_url）
    assert!(engine.cli_set_user(
        "bin:dws:dws",
        noterm_engine::CliUserPatch {
            repo_url: Some("github.com/o/valid".into()),
            ..Default::default()
        }
    ));
    assert!(engine.cli_set_user(
        "bin:bad:bad",
        noterm_engine::CliUserPatch {
            repo_url: Some("https://git.invalid/o/none".into()),
            ..Default::default()
        }
    ));

    // 绑定即获版本追踪：checkable 亮起、版本来源 = GitHost（引擎单点
    // version_source，server 的分派键与它同源）
    let snap = engine.cli_snapshot();
    let dws = snap
        .tools
        .iter()
        .find(|t| t.tool.key == "bin:dws:dws")
        .unwrap();
    assert!(dws.checkable, "绑定后可查");
    assert_eq!(
        noterm_engine::cli::status::version_source(&dws.tool, dws.repo_url.as_deref()),
        Some(VersionSource::GitRepo {
            host: noterm_engine::GitHostKind::GitHub,
            repo: "o/valid".into()
        })
    );

    // 绑定即验证：单工具检查（force=true，GUI 语义）走 GitHost 通道
    check_latest_once(
        &engine,
        &registry,
        Some(&["bin:dws:dws".to_string(), "bin:bad:bad".to_string()]),
        true,
    )
    .await;

    let snap = engine.cli_snapshot();
    let by_key = |k: &str| snap.tools.iter().find(|t| t.tool.key == k).unwrap();
    // 有效绑定：latest 写回、时间戳刷新、状态翻"有新版本"（绑定验证通过）
    let dws = by_key("bin:dws:dws");
    assert_eq!(dws.tool.latest.as_deref(), Some("2.0.0"));
    assert!(dws.tool.checked_at_ms.is_some(), "有效检查盖时间戳");
    assert_eq!(dws.status, Some(noterm_engine::CliStatus::UpdateAvailable));
    // 无效绑定：查不到 = 缺席保旧 → 停在「未检查」，不假装验证过
    let bad = by_key("bin:bad:bad");
    assert_eq!(bad.tool.latest, None);
    assert_eq!(bad.tool.checked_at_ms, None, "失败不盖时间戳");
    assert_eq!(bad.status, Some(noterm_engine::CliStatus::NotChecked));
}
