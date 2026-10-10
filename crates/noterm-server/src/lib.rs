//! NoTerm 本地 HTTP API 层：Agent / curl / 未来的 `noterm-mcp` 经它驱动引擎。
//!
//! 架构铁律（AGENTS.md / 开发规划 Phase 2 第一优先决策）：`noterm-mcp` 是瘦客户端，
//! GUI 进程内的 Engine 实例是唯一状态权威源，本 crate 就是它的对外通道。
//! 独立于 Tauri（纯 Rust + axum），GUI 壳与未来的无头宿主都能挂载同一实现。
//!
//! 安全面（Phase 2 验收项，仅绑定 127.0.0.1 之外的三道防线）：
//! - 带 Origin/Referer 且来源不在白名单 → 403（恶意网页无法跨站 fetch 打进来）；
//! - 令牌只认自定义 header `x-noterm-token`，URL 参数与 cookie 一律无效
//!   （cookie 会被浏览器自动携带使防护失效）；
//! - 令牌落盘 0600，仅本机用户可读。

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use noterm_engine::{Actor, Engine, ProjectConfig};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast;

pub mod cli_registry;

/// 默认监听端口（可用环境变量 `NOTERM_API_PORT` 覆盖）
pub const DEFAULT_PORT: u16 = 19858;

const TOKEN_HEADER: &str = "x-noterm-token";

/// 允许携带的浏览器来源（GUI 壳自身）。curl / Agent 不带 Origin，天然放行。
const ALLOWED_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
    "http://127.0.0.1:1420",
];

/// GUI 壳注入的共享状态
#[derive(Clone)]
pub struct ApiState {
    engine: Arc<Engine>,
    token: Arc<str>,
    /// CLI 最新版查询的注册表客户端（网络只在这一层；测试/镜像可换 base）
    registry: Arc<cli_registry::Registry>,
}

// ---------- 统一响应结构 ----------

#[derive(serde::Serialize)]
struct ApiErrorBody {
    ok: bool,
    error: ApiError,
}

#[derive(serde::Serialize)]
struct ApiError {
    code: &'static str,
    message: String,
}

fn ok<T: serde::Serialize>(data: T) -> Response {
    Json(json!({ "ok": true, "data": data })).into_response()
}

fn err(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    (
        status,
        Json(ApiErrorBody {
            ok: false,
            error: ApiError {
                code,
                message: message.into(),
            },
        }),
    )
        .into_response()
}

fn engine_err(e: noterm_engine::EngineError) -> Response {
    use noterm_engine::EngineError;
    let (status, code) = match &e {
        EngineError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        EngineError::AlreadyRunning | EngineError::NotRunning | EngineError::Starting => {
            (StatusCode::CONFLICT, "conflict")
        }
        // 撞 id 是冲突不是"不存在"——404 会误导调用方以为对方项目丢了
        EngineError::IdExists(_) => (StatusCode::CONFLICT, "id_exists"),
        EngineError::Spawn(_) => (StatusCode::BAD_REQUEST, "invalid_input"),
        EngineError::Io(_) | EngineError::Json(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    };
    err(status, code, e.to_string())
}

// ---------- 鉴权与跨站防护 ----------

/// 来源是否在白名单。对 Referer 这类带路径的值做安全前缀匹配：
/// `http://localhost:1420/xxx` 放行，`http://localhost:1420.evil.com` 拒绝。
fn origin_allowed(value: &str) -> bool {
    ALLOWED_ORIGINS.iter().any(|o| {
        value
            .strip_prefix(o)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
    })
}

async fn auth_middleware(
    State(state): State<ApiState>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    // 跨站防护：浏览器会自动带 Origin/Referer，非白名单来源直接拒绝；
    // curl / Agent（无浏览器语义）不带这些 header，天然放行。
    for key in ["origin", "referer"] {
        if let Some(value) = headers.get(key).and_then(|v| v.to_str().ok())
            && !origin_allowed(value)
        {
            return err(
                StatusCode::FORBIDDEN,
                "cross_site_origin",
                format!("非预期来源: {value}"),
            );
        }
    }

    // 令牌鉴权：仅认自定义 header（URL 参数与 cookie 不认）
    let provided = headers.get(TOKEN_HEADER).and_then(|v| v.to_str().ok());
    match provided {
        Some(t) if t == state.token.as_ref() => next.run(request).await,
        _ => err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            format!("缺少或错误的 {TOKEN_HEADER} header"),
        ),
    }
}

// ---------- 路由与处理器 ----------

/// 组装 API 路由。`engine` 是唯一状态权威源，`token` 为本机令牌。
pub fn build_router(engine: Arc<Engine>, token: String) -> Router {
    let state = ApiState {
        engine,
        token: token.into(),
        registry: Arc::new(cli_registry::Registry::from_env()),
    };
    Router::new()
        .route("/api/status", get(status))
        .route("/api/projects", get(list_projects).post(add_project))
        .route(
            "/api/projects/{id}",
            get(get_project).put(update_project).delete(remove_project),
        )
        .route("/api/projects/{id}/start", post(start_project))
        .route("/api/projects/{id}/stop", post(stop_project))
        .route("/api/projects/{id}/restart", post(restart_project))
        .route("/api/projects/{id}/logs", get(tail_logs))
        .route("/api/projects/{id}/live", get(live_detail))
        .route("/api/ws", get(ws_upgrade))
        .route("/api/cli", get(cli_list))
        .route("/api/cli/scan", post(cli_scan))
        .route("/api/cli/check-updates", post(cli_check_updates))
        .route("/api/cli/installations", post(cli_report_install))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .with_state(state)
}

async fn status(State(state): State<ApiState>) -> Response {
    ok(json!({
        "engine": noterm_engine::engine_info(),
        "projects": state.engine.list().len(),
    }))
}

async fn list_projects(State(state): State<ApiState>) -> Response {
    ok(state.engine.list())
}

async fn get_project(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    match state.engine.list().into_iter().find(|s| s.config.id == id) {
        Some(snapshot) => ok(snapshot),
        None => err(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("项目不存在: {id}"),
        ),
    }
}

async fn add_project(
    State(state): State<ApiState>,
    payload: Result<Json<ProjectConfig>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(config) = match payload {
        Ok(p) => p,
        Err(rej) => return err(StatusCode::BAD_REQUEST, "invalid_body", rej.body_text()),
    };
    match state.engine.add_project(config).await {
        Ok(id) => ok(json!({ "id": id })),
        Err(e) => engine_err(e),
    }
}

async fn update_project(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    payload: Result<Json<ProjectConfig>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(mut config) = match payload {
        Ok(p) => p,
        Err(rej) => return err(StatusCode::BAD_REQUEST, "invalid_body", rej.body_text()),
    };
    // 路径中的 id 是权威：防止 body 里夹带别的 id 覆盖他人项目
    config.id = id;
    match state.engine.update_project(config).await {
        Ok(()) => ok(json!({ "updated": true })),
        Err(e) => engine_err(e),
    }
}

async fn remove_project(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    match state.engine.remove_project(&id).await {
        Ok(()) => ok(json!({ "removed": true })),
        Err(e) => engine_err(e),
    }
}

/// 操作者归因：MCP 瘦客户端带 `x-noterm-client: mcp` 标识自己，
/// 其余 API 调用方（curl / Agent 脚本）归为 api。动态时间线据此区分人机
fn actor_from_headers(headers: &HeaderMap) -> Actor {
    match headers.get("x-noterm-client").and_then(|v| v.to_str().ok()) {
        Some("mcp") => Actor::Mcp,
        _ => Actor::Api,
    }
}

async fn start_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match state.engine.start(&id, actor_from_headers(&headers)).await {
        Ok(st) => ok(st),
        Err(e) => engine_err(e),
    }
}

async fn stop_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match state.engine.stop(&id, actor_from_headers(&headers)).await {
        Ok(st) => ok(st),
        Err(e) => engine_err(e),
    }
}

async fn restart_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match state
        .engine
        .restart(&id, actor_from_headers(&headers))
        .await
    {
        Ok(st) => ok(st),
        Err(e) => engine_err(e),
    }
}

/// 实时体检回填：资源采样环 / 进程树 / 探活环 / 动态事件（Agent 可直接读）
async fn live_detail(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    match state.engine.live_detail(&id) {
        Ok(detail) => ok(detail),
        Err(e) => engine_err(e),
    }
}

#[derive(Deserialize)]
struct LogsQuery {
    n: Option<u32>,
}

async fn tail_logs(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Query(q): Query<LogsQuery>,
) -> Response {
    match state
        .engine
        .tail_logs(&id, q.n.unwrap_or(200).min(2000) as usize)
    {
        Ok(lines) => ok(lines),
        Err(e) => engine_err(e),
    }
}

// ---------- CLI 工具清单域（平行域；状态权威源仍是引擎，本层只做通道与联网） ----------

async fn cli_list(State(state): State<ApiState>) -> Response {
    ok(state.engine.cli_snapshot())
}

/// 触发一次后台重扫（异步任务，防重入；结果经 cli-event 广播）
async fn cli_scan(State(state): State<ApiState>) -> Response {
    if state.engine.cli_scanning() {
        return ok(json!({ "started": false, "reason": "scanning" }));
    }
    let engine = Arc::clone(&state.engine);
    tokio::spawn(async move {
        engine.run_cli_scan().await;
    });
    ok(json!({ "started": true }))
}

#[derive(Default, Deserialize)]
struct CliCheckBody {
    /// 只查这些身份键；缺省 = 全部（与无 body 的旧调用方兼容）
    #[serde(default)]
    keys: Option<Vec<String>>,
}

/// 查询工具的最新版本（注册表 → 引擎 set_latest → cli-event 广播）。
/// body 可选指定 `keys`（身份键清单）只查个别工具；缺省查全部。
/// 异步触发即返回；结果到达经既有事件通道推送。
async fn cli_check_updates(
    State(state): State<ApiState>,
    body: Option<Json<CliCheckBody>>,
) -> Response {
    let keys = body.map(|Json(b)| b.keys).unwrap_or_default();
    let engine = Arc::clone(&state.engine);
    let registry = Arc::clone(&state.registry);
    tokio::spawn(async move {
        // HTTP 入口走节流（agent 反复触发不能打爆 GitHub 限流）；GUI 手动
        // 检查经 Tauri 命令直查不节流
        check_latest_once(&engine, &registry, keys.as_deref(), false).await;
    });
    ok(json!({ "started": true }))
}

/// 一次最新版检查：按**版本来源**（VersionSource，与安装来源解耦）分组查询，
/// 结果写回引擎。**只写确定性答案**（语义见 cli_registry::FetchOutcome）：
/// 查到 → Some(版本)；确认不存在（404 等明确否定）→ None（显式覆盖——
/// 重新检查后"没有更新源"是诚实状态）；**查询失败的键不写**——引擎里的
/// 旧 latest 与旧 checked_at 原样保留，TTL 也就不会把失败工具挡在下次
/// 重查门外（一次 Wi-Fi 抖动不能把已知最新版抹成"未检查"）。
/// `keys` 过滤只查个别工具（单工具入口）；None = 全部。
/// `force=false`（HTTP/agent 触发）时 TTL 节流：checked_at 在 6h 内的跳过，
/// GitHub 未认证限流 60 次/时/IP，批量端点不能每次全量打过去；GUI 手动
/// 检查传 force=true 不受限（用户意图明确，单次代价可接受）。
pub async fn check_latest_once(
    engine: &Arc<Engine>,
    registry: &Arc<cli_registry::Registry>,
    keys: Option<&[String]>,
    force: bool,
) {
    const LATEST_TTL_MS: u64 = 6 * 3600 * 1000;
    let snapshot = engine.cli_snapshot();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // 版本来源 → {ident（包名/仓库）→ 身份键}；checkable 判定与分派同源
    //（引擎单点 version_source，server 不再自己按 CliSource 猜）
    let mut by_target: HashMap<noterm_engine::VersionSource, HashMap<String, Vec<String>>> =
        HashMap::new();
    for entry in &snapshot.tools {
        if keys.is_some_and(|ks| !ks.contains(&entry.tool.key)) {
            continue;
        }
        if !force
            && entry
                .tool
                .checked_at_ms
                .is_some_and(|at| now.saturating_sub(at) < LATEST_TTL_MS)
        {
            continue;
        }
        let Some(target) =
            noterm_engine::cli::status::version_source(&entry.tool, entry.repo_url.as_deref())
        else {
            continue;
        };
        let ident = match &target {
            noterm_engine::VersionSource::GitRepo { repo, .. } => repo.clone(),
            _ => entry.tool.package.clone().unwrap_or_default(),
        };
        if ident.is_empty() {
            continue;
        }
        by_target
            .entry(target)
            .or_default()
            .entry(ident)
            .or_default()
            .push(entry.tool.key.clone());
    }
    let mut latest: HashMap<String, noterm_engine::CliRegistryMeta> = HashMap::new();
    // 组间也并发（有界）：GitRepo 每个仓库自成一 组，curl 直装的工具多时
    // 逐组串行 await 会把全量检查拖到分钟级（单组最坏 5s API + 10s
    // ls-remote）。与单源内的 bounded_fetch 同一并发观：对外至多 4 路在途。
    const GROUP_CONCURRENCY: usize = 4;
    let mut set = tokio::task::JoinSet::new();
    for (target, ident_map) in by_target {
        let registry = Arc::clone(registry);
        let idents: Vec<String> = ident_map.keys().cloned().collect();
        set.spawn(async move {
            let found = registry.fetch_latest(&target, &idents).await;
            (ident_map, found)
        });
        while set.len() >= GROUP_CONCURRENCY {
            if let Some(Ok((ident_map, found))) = set.join_next().await {
                merge_latest(&mut latest, ident_map, found);
            }
        }
    }
    while let Some(joined) = set.join_next().await {
        if let Ok((ident_map, found)) = joined {
            merge_latest(&mut latest, ident_map, found);
        }
    }
    if !latest.is_empty() {
        engine.set_cli_meta(latest);
    }
}

/// 一组查询结果并入写入集：失败（结果映射里缺席）的 ident 直接跳过——
/// 旧 latest 与旧 checked_at 原样保留，下次检查自然重查。查到的元数据
/// 逐字段转成引擎写入值：description/license 的 None = 本次未拿到（引擎
/// 侧保旧值）；404（确认不存在）只作用于 latest。
fn merge_latest(
    latest: &mut HashMap<String, noterm_engine::CliRegistryMeta>,
    ident_map: HashMap<String, Vec<String>>,
    found: HashMap<String, Option<cli_registry::PackageMeta>>,
) {
    for (ident, tool_keys) in ident_map {
        let Some(value) = found.get(&ident) else {
            continue;
        };
        for key in tool_keys {
            latest.insert(
                key,
                match value {
                    Some(pm) => noterm_engine::CliRegistryMeta {
                        latest: Some(pm.version.clone()),
                        description: pm.description.clone(),
                        license: pm.license.clone(),
                        // 版本历史与 latest 同批同真相源：查到即写（覆盖）；
                        // 404 分支 default() 的 history=None 同样覆盖——
                        // 源没了/不存在时留着旧时间线是撒谎
                        history: pm.history.clone(),
                        // GitHub Releases 每版摘要（P2）：已在适配器按 history
                        // 版本交集过滤；None = 本次缺席（无 release/限流/无
                        // GitHub 仓库），引擎侧同版旧摘要保旧
                        release_notes: pm.release_notes.clone(),
                    },
                    None => noterm_engine::CliRegistryMeta::default(),
                },
            );
        }
    }
}

#[derive(Deserialize)]
struct CliInstallReport {
    name: String,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    agent: Option<String>,
}

/// Agent 安装上报（MCP 闭环）：只写归因记录，无任何系统写操作。
/// `agent` 缺省归 "api"；上报字段最小化（不含命令原文与环境快照）。
/// 字段在服务端统一 trim（与 MCP 路径口径一致）+ 长度上限（持有令牌的
/// 调用方不该能把任意长字符串持久化进缓存档与 UI）。
async fn cli_report_install(
    State(state): State<ApiState>,
    payload: Result<Json<CliInstallReport>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(report) = match payload {
        Ok(p) => p,
        Err(rej) => return err(StatusCode::BAD_REQUEST, "invalid_body", rej.body_text()),
    };
    /// 字段规范化失败原因（小枚举——Result 的 Err 变体不该扛整个 Response）
    #[derive(Clone, Copy)]
    enum FieldError {
        Empty,
        TooLong,
    }
    impl FieldError {
        fn response(self) -> Response {
            match self {
                Self::Empty => err(StatusCode::BAD_REQUEST, "invalid_input", "name 不能为空"),
                Self::TooLong => err(
                    StatusCode::BAD_REQUEST,
                    "invalid_input",
                    "字段过长（≤256 字符）",
                ),
            }
        }
    }
    /// 必填字段：trim 后 1..=256 字符（标识符都是短文本，256 足够宽裕；
    /// 超长拒绝而非截断——截断的包名会认领到错工具）
    fn norm_required(value: &str) -> Result<String, FieldError> {
        const MAX: usize = 256;
        let t = value.trim();
        if t.is_empty() {
            Err(FieldError::Empty)
        } else if t.len() > MAX {
            Err(FieldError::TooLong)
        } else {
            Ok(t.to_string())
        }
    }
    /// 可选字段：空白归一为 None，其余同必填的上限约束
    fn norm_optional(value: Option<&str>) -> Result<Option<String>, FieldError> {
        match value.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(None),
            Some(s) if s.len() <= 256 => Ok(Some(s.to_string())),
            Some(_) => Err(FieldError::TooLong),
        }
    }
    let name = match norm_required(&report.name) {
        Ok(v) => v,
        Err(e) => return e.response(),
    };
    let (package, version) = match (
        norm_optional(report.package.as_deref()),
        norm_optional(report.version.as_deref()),
    ) {
        (Ok(p), Ok(v)) => (p, v),
        (Err(e), _) | (_, Err(e)) => return e.response(),
    };
    let agent = match norm_optional(report.agent.as_deref()) {
        Ok(v) => v.unwrap_or_else(|| "api".to_string()),
        Err(e) => return e.response(),
    };
    let attribution =
        state
            .engine
            .report_cli_install(&name, package.as_deref(), version.as_deref(), &agent);
    ok(json!({ "recorded": true, "attribution": attribution, "source_hint": report.source }))
}

// ---------- WebSocket 推送 ----------

/// 连接即推当前全量快照，之后增量推状态变更（service-event）与日志行（service-log）。
/// 鉴权复用同一中间件层（握手请求先过 token / Origin 检查才允许升级）。
async fn ws_upgrade(State(state): State<ApiState>, websocket: WebSocketUpgrade) -> Response {
    websocket.on_upgrade(move |socket| ws_forward(state, socket))
}

async fn ws_forward(state: ApiState, mut socket: WebSocket) {
    // 先订阅后快照：若顺序相反，快照与订阅之间隔着一次网络 await，窗口内的
    // 状态变更对该客户端永久丢失（安静服务的最后一次翻转再无后续事件纠正）。
    // 先订阅的代价只是可能收到快照已包含的事件——ServiceState.seq 单调，
    // 客户端按 seq 丢弃乱序即可。
    let mut events = state.engine.subscribe_events();
    let mut logs = state.engine.subscribe_logs();
    let mut configs = state.engine.subscribe_config_events();
    let mut cli_events = state.engine.subscribe_cli_events();
    let mut projects = state.engine.subscribe_projects_changed();

    // 首帧：当前全量快照，客户端无需先拉列表
    let snapshot = json!({ "type": "snapshot", "payload": state.engine.list() });
    if socket
        .send(Message::text(snapshot.to_string()))
        .await
        .is_err()
    {
        return;
    }

    let mut ping = tokio::time::interval(std::time::Duration::from_secs(30));
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // interval 的首个 tick 立即完成：吃掉它，握手后不立刻 ping
    ping.tick().await;

    loop {
        tokio::select! {
            changed = projects.recv() => {
                if matches!(changed, Err(broadcast::error::RecvError::Closed)) {
                    break;
                }
                // 配置增删改沿用完整快照消息；积压时也通过当前快照恢复。
                let snapshot = json!({ "type": "snapshot", "payload": state.engine.list() });
                if socket.send(Message::text(snapshot.to_string())).await.is_err() {
                    break;
                }
            }
            // 半开连接自愈：安静服务可能长时间无事件可推，周期 ping 让对端
            // 死亡时 send 失败、连接及时回收（浏览器/reqwest 都会自动回 pong）
            _ = ping.tick() => {
                if socket.send(Message::Ping(vec![].into())).await.is_err() {
                    break;
                }
            }
            ev = events.recv() => match ev {
                Ok(ev) => {
                    let msg = json!({ "type": "service-event", "payload": ev });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                // 广播积压：丢弃并继续，客户端可经 HTTP 全量拉取自愈
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            lg = logs.recv() => match lg {
                Ok(lg) => {
                    let msg = json!({ "type": "service-log", "payload": lg });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            cfg = configs.recv() => match cfg {
                Ok(cfg) => {
                    let msg = json!({ "type": "service-config", "payload": cfg });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            ce = cli_events.recv() => match ce {
                Ok(ce) => {
                    // CLI 清单域事件：载荷只有 seq，消费方拉 GET /api/cli 全量
                    let msg = json!({ "type": "cli-event", "payload": ce });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                // axum 自动回应 Ping；Pong 和数据帧不会结束推送连接。
                Some(Ok(_)) => {},
            },
        }
    }
}

// ---------- 令牌管理与宿主辅助 ----------

/// 生成 256 位随机令牌（优先 /dev/urandom；失败退化为时间熵，macOS 上基本
/// 不会走到。随机源语义见 noterm_engine::random_bytes_or_time：绝不半随机半零）
pub fn generate_token() -> String {
    let buf = noterm_engine::random_bytes_or_time::<32>();
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// 覆盖写入令牌文件（0600，仅本机用户可读）。GUI 重置令牌后调用，
/// noterm-mcp 二进制下次启动读取即拿到新值。
pub fn write_token(path: &std::path::Path, token: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(token.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(path, token)?;
    Ok(())
}

/// 读取或创建令牌文件（0600，仅本机用户可读）。令牌跨重启稳定，
/// Agent / MCP 配置一次即可长期使用。
pub fn load_or_create_token(path: &std::path::Path) -> std::io::Result<String> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    let token = generate_token();
    write_token(path, &token)?;
    Ok(token)
}

/// 绑定 127.0.0.1 并启动服务（GUI 壳 / 无头宿主在后台任务里调用）
pub async fn serve(router: Router, port: u16) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    axum::serve(listener, router)
        .await
        .map_err(|e| std::io::Error::other(format!("HTTP 服务异常退出: {e}")))
}
