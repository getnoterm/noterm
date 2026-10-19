//! Tauri 壳层：把 noterm-engine 暴露为前端 command，并把引擎事件转发为全局事件。
//!
//! 状态权威源原则：GUI 进程内的 Engine 实例是唯一事实来源（Phase 2 的
//! `noterm-mcp` 将作为瘦客户端经本地 HTTP 与本实例对话）。

use noterm_engine::{
    CliRunError, DetectedCommand, Engine, EngineError, LiveDetail, LogLine, ProjectConfig,
    ServiceSnapshot, ServiceState,
};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};

#[macro_use]
mod cli_commands;
mod menu;
mod terminal;
mod tray;

use cli_commands::{
    cli_check_updates, cli_fetch_help, cli_rescan, cli_run_action, cli_run_user_command,
    cli_set_user, cli_snapshot,
};

/// 托盘菜单文案语言（跟随前端设置页；持久化到应用数据目录 locale 文件）
pub const DEFAULT_LOCALE: &str = "zh";

/// 托管的应用状态。命令入口先克隆 Arc 再释放锁，避免守卫跨越 await。
pub struct AppState {
    pub engine: Arc<Engine>,
    /// 令牌落盘路径（0600），设置页展示接入信息用
    pub token_path: std::path::PathBuf,
    /// 本地 API 端口（NOTERM_API_PORT 可覆盖默认值）
    pub api_port: u16,
    /// UI 语言（zh / en），托盘菜单文案跟随
    pub locale: String,
    /// 默认终端 id（terminal 模块候选白名单内；「使用终端打开」动作用）
    pub terminal: String,
}

fn engine_of(state: &tauri::State<'_, Mutex<AppState>>) -> Arc<Engine> {
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .engine
        .clone()
}

/// 命令层结构化错误：code = 封闭机器码（前端 i18n 键 errors.<code>），
/// detail = 技术细节供 `{detail}` 插值，hint = 可选网络病因码（前端
/// errors.hints.<code> 追加展示）。前端据此本地化 toast/错误条，不把
/// 引擎细节串直接铺进界面（2026-10-11 错误码裁定）。HTTP/MCP 侧不受
/// 影响（server 直返英文 Display，Agent 口径）。
#[derive(serde::Serialize)]
pub struct CmdError {
    pub code: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl CmdError {
    fn raw(detail: impl Into<String>) -> Self {
        Self {
            code: "internal".into(),
            detail: detail.into(),
            hint: None,
        }
    }

    /// 无技术细节的语义错误（纯码）
    fn coded(code: &str) -> Self {
        Self {
            code: code.into(),
            detail: String::new(),
            hint: None,
        }
    }

    /// 带技术细节的语义错误
    fn coded_detail(code: &str, detail: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            detail: detail.into(),
            hint: None,
        }
    }
}

impl From<EngineError> for CmdError {
    fn from(e: EngineError) -> Self {
        Self {
            code: e.code().into(),
            detail: e.detail(),
            hint: None,
        }
    }
}

impl From<CliRunError> for CmdError {
    fn from(e: CliRunError) -> Self {
        Self {
            code: e.code.into(),
            detail: e.detail,
            hint: e.hint.map(str::to_string),
        }
    }
}

impl From<String> for CmdError {
    fn from(s: String) -> Self {
        Self::raw(s)
    }
}

impl From<&str> for CmdError {
    fn from(s: &str) -> Self {
        Self::raw(s)
    }
}

type CmdResult<T> = Result<T, CmdError>;

#[tauri::command]
fn engine_info() -> String {
    noterm_engine::engine_info()
}

/// "打开已有项目"流程：从目录的清单/入口文件推断启动命令（识别不到返回 None，交给用户手填）
#[tauri::command]
fn detect_project_command(path: String) -> Option<DetectedCommand> {
    noterm_engine::manifest::detect_command(std::path::Path::new(&path))
}

/// 容器目录：只扫一层列举可运行的子项目候选，交由用户选择导入
#[tauri::command]
fn detect_subprojects(path: String) -> Vec<DetectedCommand> {
    noterm_engine::manifest::detect_subprojects(std::path::Path::new(&path))
}

/// 系统强调色（System Settings → Appearance）：读取全局偏好换算十六进制色值。
/// AppleAccentColor：0 红 / 1 橙 / 2 黄 / 3 绿 / 4 蓝 / 5 紫 / 6 粉；
/// -1 或未设置（多彩色）→ 再看 AppleAquaColorVariant（6 = 石墨）；其余回退默认蓝。
/// 第一版只在启动时由前端调用一次，不做实时监听。
#[tauri::command]
fn read_accent_color() -> Option<String> {
    fn read_int(key: &str) -> Option<i32> {
        let out = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", key])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }
    let hex = match read_int("AppleAccentColor") {
        Some(0) => "#FF3B30",
        Some(1) => "#FF9500",
        Some(2) => "#FFCC00",
        Some(3) => "#34C759",
        Some(4) => "#007AFF",
        Some(5) => "#BF5AF2",
        Some(6) => "#FF2D55",
        _ => {
            if read_int("AppleAquaColorVariant") == Some(6) {
                "#8E8E93" // 石墨
            } else {
                return None; // 多彩色 / 未设置：保留应用默认蓝
            }
        }
    };
    Some(hex.to_string())
}

#[tauri::command]
fn list_projects(state: tauri::State<'_, Mutex<AppState>>) -> CmdResult<Vec<ServiceSnapshot>> {
    Ok(engine_of(&state).list())
}

#[tauri::command]
async fn add_project(
    state: tauri::State<'_, Mutex<AppState>>,
    config: ProjectConfig,
) -> CmdResult<String> {
    engine_of(&state)
        .add_project(config)
        .await
        .map_err(CmdError::from)
}

#[tauri::command]
async fn update_project(
    state: tauri::State<'_, Mutex<AppState>>,
    config: ProjectConfig,
) -> CmdResult<()> {
    engine_of(&state)
        .update_project(config)
        .await
        .map_err(CmdError::from)
}

#[tauri::command]
async fn remove_project(state: tauri::State<'_, Mutex<AppState>>, id: String) -> CmdResult<()> {
    engine_of(&state)
        .remove_project(&id)
        .await
        .map_err(CmdError::from)
}

#[tauri::command]
async fn start_service(
    state: tauri::State<'_, Mutex<AppState>>,
    id: String,
) -> CmdResult<ServiceState> {
    engine_of(&state)
        .start(&id, noterm_engine::Actor::Gui)
        .await
        .map_err(CmdError::from)
}

#[tauri::command]
async fn stop_service(
    state: tauri::State<'_, Mutex<AppState>>,
    id: String,
) -> CmdResult<ServiceState> {
    engine_of(&state)
        .stop(&id, noterm_engine::Actor::Gui)
        .await
        .map_err(CmdError::from)
}

#[tauri::command]
async fn restart_service(
    state: tauri::State<'_, Mutex<AppState>>,
    id: String,
) -> CmdResult<ServiceState> {
    engine_of(&state)
        .restart(&id, noterm_engine::Actor::Gui)
        .await
        .map_err(CmdError::from)
}

/// 详情页右栏实时体检回填：资源采样环 / 进程树 / 探活环 / 动态事件。
/// 历史归引擎持有，前端按 3s 轮询同一命令，切页签不丢曲线
#[tauri::command]
fn live_detail(state: tauri::State<'_, Mutex<AppState>>, id: String) -> CmdResult<LiveDetail> {
    engine_of(&state).live_detail(&id).map_err(CmdError::from)
}

#[tauri::command]
fn clear_project_logs(
    state: tauri::State<'_, Mutex<AppState>>,
    project_id: String,
) -> CmdResult<()> {
    engine_of(&state)
        .clear_logs(&project_id)
        .map_err(CmdError::from)
}

#[tauri::command]
fn tail_logs(
    state: tauri::State<'_, Mutex<AppState>>,
    id: String,
    n: u32,
) -> CmdResult<Vec<LogLine>> {
    engine_of(&state)
        .tail_logs(&id, n as usize)
        .map_err(CmdError::from)
}

/// 拖拽落点校验：路径是否为目录
#[tauri::command]
fn path_is_dir(path: String) -> bool {
    std::path::Path::new(&path).is_dir()
}

/// 设置页展示的 MCP 接入信息：端口、令牌、noterm-mcp 二进制路径。bin_path
/// 优先返回 staged copy 的稳定路径（应用数据目录 bin/ 下，跨 app 更新/
/// 挪动/translocation 不变——Agent 配一次终身有效）；staging 缺位时回落
/// bundle 推导路径并报 bin_ready=false，设置页据此给人话提示而非假路径
#[derive(serde::Serialize)]
struct McpInfo {
    port: u16,
    token: String,
    bin_path: String,
    bin_ready: bool,
}

#[tauri::command]
fn mcp_info(app: tauri::AppHandle, state: tauri::State<'_, Mutex<AppState>>) -> CmdResult<McpInfo> {
    let s = state.lock().unwrap_or_else(|e| e.into_inner());
    let fallback = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("noterm-mcp")))
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "noterm-mcp".into());
    let (bin_path, bin_ready) = match mcp_staged_path(&app) {
        Some(p) if p.is_file() => (p.to_string_lossy().to_string(), true),
        _ => (fallback, false),
    };
    let token = noterm_server::load_or_create_token(&s.token_path)
        .map_err(|e| CmdError::raw(e.to_string()))?;
    Ok(McpInfo {
        port: s.api_port,
        token,
        bin_path,
        bin_ready,
    })
}

/// staged copy 的目标路径（应用数据目录 bin/noterm-mcp——分发契约路径，
/// 公开后不可再改，见 vault 迭代文档 noterm-mcp分发-规划）
fn mcp_staged_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("bin").join("noterm-mcp"))
}

/// 原子落位一份文件（tmp + rename + 0o755）：同文件系统内 rename 原子替换，
/// 运行中的旧副本按 Unix 惯例继续持有旧 inode；失败清理 tmp。独立成纯
/// 函数以便单测
fn stage_file_atomic(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    if let Some(dir) = dst.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = dst.with_extension("tmp");
    std::fs::copy(src, &tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    match std::fs::rename(&tmp, dst) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// MCP 分发 staged copy（2026-10-09 定稿）：启动时把 noterm-mcp 拷到应用
/// 数据目录 bin/ 下——该路径跨 app 更新/挪动/translocation 稳定，Agent 配
/// 一次终身有效；app 自写文件无隔离属性（ad-hoc 分发零额外放行步骤）。
/// 源候选按优先级：exe 同目录（打包形态 externalBin 落在 Contents/MacOS/；
/// dev 形态恰为 target/debug 同口味构建）、../release/（dev 用 pnpm
/// build:mcp 的产物）。字节一致跳过；不一致原子替换。任何失败静默降级：
/// mcp_info 报 bin_ready=false 由设置页人话提示，不阻断启动；缺源不删
/// 既有 staged（旧版本继续可用直到下次成功刷新）
fn stage_mcp_binary(app: &tauri::AppHandle) {
    let Some(dst) = mcp_staged_path(app) else {
        return;
    };
    let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.to_path_buf()))
    else {
        return;
    };
    let candidates = [
        exe_dir.join("noterm-mcp"),
        exe_dir.join("../release/noterm-mcp"),
    ];
    let Some(src) = candidates.iter().find(|p| p.is_file()) else {
        return;
    };
    if let (Ok(a), Ok(b)) = (std::fs::read(src), std::fs::read(&dst))
        && a == b
    {
        return;
    }
    let _ = stage_file_atomic(src, &dst);
}

/// 打开设置独立窗口（settings.html，2026-10-05 自主窗口模态迁移）。单例
/// 语义：窗口在 tauri.conf 静态定义（visible: false 启动即建、状态常驻），
/// 关闭走全局 CloseRequested → hide 不销毁——重开只是 show + 置前，
/// macOS 设置窗口的即开即用惯例。⌘,（菜单事件经前端）与工具栏入口共用
#[tauri::command]
fn open_settings(app: tauri::AppHandle) -> CmdResult<()> {
    let window = app
        .get_webview_window("settings")
        .ok_or_else(|| CmdError::coded("settings_window_missing"))?;
    // 最小化状态下 show/set_focus 不还原图标——先 unminimize 才能唤回窗口
    let _ = window.unminimize();
    window.show().map_err(|e| CmdError::raw(e.to_string()))?;
    window
        .set_focus()
        .map_err(|e| CmdError::raw(e.to_string()))?;
    Ok(())
}

/// 前端语言切换同步：持久化到应用数据目录（跨重启生效），并立即重建托盘菜单文案
#[tauri::command]
fn set_locale(
    app: tauri::AppHandle,
    state: tauri::State<'_, Mutex<AppState>>,
    locale: String,
) -> CmdResult<()> {
    // 目前仅中英两语；未知值归一到中文
    let locale = if locale == "en" { "en" } else { "zh" }.to_string();
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| CmdError::raw(e.to_string()))?;
    std::fs::write(data_dir.join("locale"), &locale).map_err(|e| CmdError::raw(e.to_string()))?;
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .locale
        .clone_from(&locale);
    // 文案跟随语言的有两处：托盘菜单 + 系统菜单栏（App/View 组自定义项）。
    // 只重建托盘会让菜单栏滞留在旧语言直到重启
    tray::rebuild(&app).map_err(|e| CmdError::raw(e.to_string()))?;
    menu::build_and_set(&app, &locale).map_err(|e| CmdError::raw(e.to_string()))?;
    Ok(())
}

/// 当前持久化的 UI 语言。前端启动时读回对账（i18n.ts initI18n）：本文件是
/// 唯一权威，localStorage 只作首绘缓存——前端不再反向推送，两处存储不会
/// 各说各话（菜单栏语言与界面语言分叉，2026-10-11 实录）
#[tauri::command]
fn get_locale(state: tauri::State<'_, Mutex<AppState>>) -> String {
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .locale
        .clone()
}

// ---------- 网络代理（设置 → 网络；0.9.2） ----------

/// 设置页网络分区的视图：完整配置 + 生效来源/地址（已抹凭据）+ Auto 档
/// 两个来源各自的检出结果（透明化行）。展示地址只做诊断参考，不回传
/// 凭据（铁律：token 只进进程环境）
#[derive(serde::Serialize)]
struct NetworkSettingsView {
    config: noterm_engine::proxy::NetworkConfig,
    effective_source: noterm_engine::ProxySource,
    effective_address: Option<String>,
    /// Auto 透明化：终端环境变量 / macOS 系统代理各自检出的地址（None=未设置）
    auto_shell: Option<String>,
    auto_system: Option<String>,
}

#[tauri::command]
async fn get_network_settings() -> CmdResult<NetworkSettingsView> {
    let config = noterm_engine::proxy::current_config();
    let resolved = noterm_engine::proxy::resolve(&config.mode).await;
    let (auto_shell, auto_system) = noterm_engine::proxy::auto_sources().await;
    Ok(NetworkSettingsView {
        config,
        effective_source: resolved.source,
        effective_address: resolved.display_address(),
        auto_shell,
        auto_system,
    })
}

/// 保存网络配置（模式/绕过列表/服务开关）：校验 → 规整 → 持久化
/// network.json → 引擎全局即时生效（后续 spawn 与版本检测即用新值，
/// registry 客户端按签名热重建）→ 广播事件
#[tauri::command]
async fn set_network_settings(
    app: tauri::AppHandle,
    config: noterm_engine::proxy::NetworkConfig,
) -> CmdResult<()> {
    if let noterm_engine::ProxyMode::Custom { url } = &config.mode
        && !noterm_engine::proxy::looks_like_proxy_url(url)
    {
        return Err(CmdError::coded("proxy_invalid_scheme"));
    }
    // 绕过条目规整：去空白、拒含逗号/空格的条目（列表本身以逗号拼接进
    // no_proxy，条目内出现逗号会劈出假条目）、去重
    let mut bypass: Vec<String> = Vec::new();
    for entry in &config.bypass {
        let e = entry.trim();
        if e.is_empty() {
            continue;
        }
        if e.contains(',') || e.chars().any(char::is_whitespace) {
            return Err(CmdError::coded_detail("proxy_bad_no_proxy_entry", e));
        }
        if !bypass.iter().any(|x| x == e) {
            bypass.push(e.to_string());
        }
    }
    let config = noterm_engine::proxy::NetworkConfig { bypass, ..config };
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| CmdError::raw(e.to_string()))?;
    let json = serde_json::to_string(&config).map_err(|e| CmdError::raw(e.to_string()))?;
    std::fs::write(data_dir.join("network.json"), json)
        .map_err(|e| CmdError::raw(e.to_string()))?;
    noterm_engine::proxy::set_config(config.clone());
    let _ = app.emit("network-changed", &config);
    Ok(())
}

/// 测试连接：对候选模式（未保存也行）做一次真实握手，返回耗时/失败原因。
/// 失败原因经引擎侧抹凭据；探测目标 = brew 版本数据源（直连最疼的路线）
#[derive(serde::Serialize)]
struct ProxyTestResult {
    ok: bool,
    elapsed_ms: u64,
    detail: Option<String>,
}

#[tauri::command]
async fn test_proxy(mode: noterm_engine::ProxyMode) -> CmdResult<ProxyTestResult> {
    let resolved = noterm_engine::proxy::resolve(&mode).await;
    match noterm_engine::proxy::probe_connectivity(&resolved).await {
        Ok(d) => Ok(ProxyTestResult {
            ok: true,
            elapsed_ms: d.as_millis() as u64,
            detail: None,
        }),
        Err(e) => Ok(ProxyTestResult {
            ok: false,
            elapsed_ms: 0,
            detail: Some(e),
        }),
    }
}

/// 批量重启运行中的服务（网络设置变更后「重启 N 个服务」一键应用）
#[derive(serde::Serialize)]
struct RestartRunningResult {
    ok_count: usize,
    failed: Vec<(String, String)>,
}

#[tauri::command]
async fn restart_running_services(
    state: tauri::State<'_, Mutex<AppState>>,
) -> CmdResult<RestartRunningResult> {
    let engine = engine_of(&state);
    let (ok_count, failed) = engine.restart_running(noterm_engine::Actor::Gui).await;
    Ok(RestartRunningResult { ok_count, failed })
}

/// 某工具最近一次动作的输出留档（详情页「动作输出」卡冷开时补齐）
#[tauri::command]
fn cli_action_log(
    state: tauri::State<'_, Mutex<AppState>>,
    key: String,
) -> Option<noterm_engine::cli::CliActionLog> {
    engine_of(&state).cli_action_log(&key)
}

// ---------- 终端集成（terminal.rs；仅 GUI 入口的动作，见模块头注释） ----------

/// 设置页「终端」下拉的数据源：检测到的终端 + 当前默认
#[derive(serde::Serialize)]
struct TerminalList {
    current: String,
    apps: Vec<terminal::TerminalApp>,
}

#[tauri::command]
fn terminal_list(app: tauri::AppHandle, state: tauri::State<'_, Mutex<AppState>>) -> TerminalList {
    let current = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .terminal
        .clone();
    let home = app.path().home_dir().ok();
    TerminalList {
        current,
        apps: terminal::detect(home.as_deref()),
    }
}

/// 在默认终端中打开目录（项目工作目录 / 工具二进制目录，目录语义）
#[tauri::command]
async fn terminal_open(state: tauri::State<'_, Mutex<AppState>>, dir: String) -> CmdResult<()> {
    // 存档里的终端可能已卸载：执行时再归一一次，未知值回落 Terminal
    let term = terminal::normalize(&state.lock().unwrap_or_else(|e| e.into_inner()).terminal);
    terminal::open_in(&term, std::path::Path::new(&dir)).await
}

/// 设置默认终端（持久化 app-data/terminal，立即生效；未知 id 拒绝）
#[tauri::command]
fn terminal_set_default(
    app: tauri::AppHandle,
    state: tauri::State<'_, Mutex<AppState>>,
    terminal_id: String,
) -> CmdResult<()> {
    if !terminal::is_known(&terminal_id) {
        return Err(CmdError::coded_detail("unknown_terminal", terminal_id));
    }
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| CmdError::raw(e.to_string()))?;
    std::fs::write(data_dir.join("terminal"), &terminal_id)
        .map_err(|e| CmdError::raw(e.to_string()))?;
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .terminal
        .clone_from(&terminal_id);
    Ok(())
}

/// 旧 id（run.noterm.app）遗留目录的一次性迁移，见 setup 处注释。
/// 存档（projects.json / locale / agent-token）搬进新 id 的数据目录后删除旧目录；
/// WebKit / Caches 下的旧 id 目录是系统按 id 生成的缓存态，直接删除。
fn migrate_legacy_identifier_dirs(app: &tauri::App) {
    let Ok(new_dir) = app.path().app_data_dir() else {
        return;
    };
    let Ok(home) = app.path().home_dir() else {
        return;
    };
    let legacy_data = home.join("Library/Application Support/run.noterm.app");
    if legacy_data.is_dir() {
        let _ = std::fs::create_dir_all(&new_dir);
        let mut all_moved = true;
        if let Ok(entries) = std::fs::read_dir(&legacy_data) {
            for entry in entries.flatten() {
                let to = new_dir.join(entry.file_name());
                // 目标已存在（新数据更新）时跳过：绝不覆盖新目录里的内容
                if to.exists() || std::fs::rename(entry.path(), &to).is_err() {
                    all_moved = false;
                }
            }
        }
        if all_moved {
            let _ = std::fs::remove_dir_all(&legacy_data);
        } else {
            eprintln!(
                "legacy data dir migration incomplete; kept for manual handling: {}",
                legacy_data.display()
            );
        }
    }
    for stale in [
        home.join("Library/WebKit/run.noterm.app"),
        home.join("Library/Caches/run.noterm.app"),
    ] {
        if stale.is_dir() {
            let _ = std::fs::remove_dir_all(&stale);
        }
    }
}

/// 红绿灯位置自愈（macOS）：强制 tao 内容视图重绘。
/// tao 在自身视图 drawRect 里重应用 trafficLightPosition（见 tao view.rs draw_rect），
/// 但 macOS 重排标题栏（hide/show、激活切换等）后不会再触发它的 drawRect，
/// 按钮就停留在被重排后的默认贴顶位。setNeedsDisplay 让 tao 立即重跑一次布局。
#[cfg(target_os = "macos")]
fn force_content_redraw(ns_view: *mut std::ffi::c_void) {
    if ns_view.is_null() {
        return;
    }
    unsafe {
        let view = ns_view as *mut objc2::runtime::AnyObject;
        let _: () = objc2::msg_send![view, setNeedsDisplay: true];
    }
}

/// 系统辅助功能「降低透明度」是否开启（macOS 10.10+）。
/// 开启时摘除 vibrancy、前端把半透明背景降级为实色——用户显式要求降低
/// 合成开销与视觉透明。CSS 媒体查询（prefers-reduced-transparency）要
/// Safari 17 的 WKWebView 才有，macOS 13 基线不可依赖，故直读 NSWorkspace。
#[cfg(target_os = "macos")]
fn read_reduce_transparency() -> bool {
    unsafe {
        let workspace: *mut objc2::runtime::AnyObject =
            objc2::msg_send![objc2::class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return false;
        }
        let reduced: bool =
            objc2::msg_send![workspace, accessibilityDisplayShouldReduceTransparency];
        reduced
    }
}

/// 按设置应用/摘除窗口毛玻璃（前端背景实色化由 CSS 类负责）
#[cfg(target_os = "macos")]
fn apply_window_vibrancy(window: &tauri::WebviewWindow, enabled: bool) {
    use window_vibrancy::{NSVisualEffectMaterial, apply_vibrancy, clear_vibrancy};
    if enabled {
        if let Err(e) = apply_vibrancy(window, NSVisualEffectMaterial::Sidebar, None, None) {
            eprintln!("vibrancy apply failed (falling back to solid color): {e}");
        }
    } else {
        let _ = clear_vibrancy(window);
    }
}

/// 前端启动时的初始值查询（变化事件只在翻转时发，前端错过首发也不能卡旧态）
#[tauri::command]
fn reduce_transparency() -> bool {
    #[cfg(target_os = "macos")]
    {
        read_reduce_transparency()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // 单实例保护必须最先注册：第二个实例激活已有窗口后直接退出，
        // 不进入 setup——否则会 Engine::load 抢接管/交错写同一存档
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                // 二次启动唤回主窗口：最小化时 show/set_focus 不还原图标，须先 unminimize
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        // macOS 规范：点红色关闭键只隐藏窗口（应用常驻 Dock，服务监督不中断），
        // 点击 Dock 图标经 RunEvent::Reopen 恢复窗口；Cmd+Q 仍完整退出
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                let _ = window.hide();
                api.prevent_close();
            }
            // 红绿灯自愈：macOS 会在 hide/show、失焦等时机重排标题栏，把按钮打回
            // 默认贴顶位；tao 只在自家内容视图重绘时应用 trafficLightPosition，
            // 不会跟着重排——这里借事件时机强制重绘，让 inset 重新生效
            tauri::WindowEvent::Focused(_) | tauri::WindowEvent::Resized(_) => {
                #[cfg(target_os = "macos")]
                force_content_redraw(window.ns_view().unwrap_or(std::ptr::null_mut()));
            }
            _ => {}
        })
        .setup(|app| {
            // 旧 identifier（run.noterm.app）以 .app 结尾：Tauri 按它命名的数据目录
            // （Application Support / WebKit / Caches 下的同名目录）在 LaunchServices
            // 眼里长得像 App 壳，会被注册成幽灵 bundle 与真身争抢通知投递身份——
            // 打包版系统通知静默失效的根因。换 id 后必须搬走存档并删除旧目录，
            // 让 LS 无从认领（详见 AGENTS.md 已知坑）。必须先于其余初始化执行。
            migrate_legacy_identifier_dirs(app);
            // MCP 分发 staged copy：越早落位越好（Agent 可能早于用户打开
            // 设置页就在配 MCP）；失败静默降级，不阻断启动
            stage_mcp_binary(app.handle());

            // 通知投递身份：mac-notification-sys 内部默认查询必然失败，回退
            // com.apple.Terminal（dev 下通知挂终端图标）。显式声明本应用身份后，
            // LaunchServices 须能解析该 id——dev 环境靠图标壳 App
            // （~/Applications/NoTerm-dev-icon.app，见 AGENTS.md 已知坑），
            // 打包安装正式版后即真身。须在首条通知前调用，且全程仅此一次。
            if let Err(e) = mac_notification_sys::set_application(&app.config().identifier) {
                eprintln!("notification identity not set; notifications will show the Terminal icon (fix notes in AGENTS.md known pitfalls): {e}");
            }

            // 引擎状态持久化到应用数据目录：~/Library/Application Support/run.noterm.desktop/
            let data_dir = app.path().app_data_dir()?;
            let store_path = data_dir.join("projects.json");
            // 日志持久化：logs/<project_id>.log（1MB 上限截半压实），启动时回填内存环
            let engine = Arc::new(Engine::load_with_logs(store_path, data_dir.join("logs")));

            // UI 语言：从应用数据目录恢复（set_locale 持久化），缺省中文
            let locale = std::fs::read_to_string(data_dir.join("locale"))
                .map(|l| l.trim().to_string())
                .unwrap_or_default();
            let locale = if locale == "en" { "en" } else { "zh" }.to_string();

            // 默认终端：同款裸文件持久化（terminal_set_default 写）；存档里的
            // 终端可能已卸载，读入即按候选白名单归一，未知值回落 Terminal
            let terminal = std::fs::read_to_string(data_dir.join("terminal"))
                .map(|t| terminal::normalize(t.trim()))
                .unwrap_or_else(|_| "Terminal".to_string());

            // 网络代理配置（设置 → 网络）：恢复到引擎全局——后台扫描/版本
            // 检测/CLI 动作/服务代理注入都读它；缺省 Auto（终端环境语义）。
            // 旧档（仅 mode 一个字段）靠新字段的 serde 默认值自然兼容；
            // 畸形存档（手改 network.json）serde 失败回落默认，不阻断启动
            if let Some(config) = std::fs::read_to_string(data_dir.join("network.json"))
                .ok()
                .and_then(|text| {
                    serde_json::from_str::<noterm_engine::proxy::NetworkConfig>(&text).ok()
                })
            {
                noterm_engine::proxy::set_config(config);
            }

            // 退出清理与托盘事件循环仍需引用引擎：manage 前先克隆 Arc
            let engine_state = Arc::clone(&engine);

            // 接管看门狗：核对幸存进程组，被接管进程消亡时把状态落回 stopped
            tauri::async_runtime::spawn(Arc::clone(&engine).run_adopt_watch());
            // CLI 清单首次后台扫描（绝不阻塞启动；内部自带防重入）
            tauri::async_runtime::spawn(Arc::clone(&engine).run_cli_scan());
            // 实时体检观察任务：资源采样 / 访问探活 / 引擎自主行为归档
            tauri::async_runtime::spawn(Arc::clone(&engine).run_metrics_watch());

            // 应用菜单栏（macOS）：App/Edit/View/Window 四组；自定义项回传前端分发
            if let Err(e) = menu::build_and_set(app.handle(), &locale) {
                eprintln!("menu bar build failed: {e}");
            }
            {
                let handle = app.handle().clone();
                app.on_menu_event(move |_app, event| menu::on_menu_event(&handle, &event));
            }

            // 毛玻璃材质（macOS）：sidebar 材质 + 窗口透明（CSS 侧配合半透明底色）。
            // 失败静默降级为实色窗口。系统辅助功能「降低透明度」开启时不挂材质，
            // 并持续观察该设置：翻转即摘除/恢复 vibrancy 并广播前端（CSS 类
            // 同步把半透明背景降级为实色）。轮询而非通知中心：一个 bool 的
            // 直读成本可忽略，免去 block2/通知中心的原生桥接
            #[cfg(target_os = "macos")]
            if let Some(window) = app.get_webview_window("main") {
                let reduced = read_reduce_transparency();
                apply_window_vibrancy(&window, !reduced);
                let window = window.clone();
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let mut last = reduced;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        let now = read_reduce_transparency();
                        if now != last {
                            last = now;
                            apply_window_vibrancy(&window, !now);
                            let _ = handle.emit("reduce-transparency", now);
                        }
                    }
                });
            }

            // 本地 HTTP API（Phase 2）：GUI 进程内 Engine 是唯一状态权威源，
            // Agent / curl / noterm-mcp 经 127.0.0.1 API 驱动同一实例。
            // 令牌落盘应用数据目录（0600），跨重启稳定；端口绑定失败只降级日志提示，
            // GUI 功能不受影响。NOTERM_API_PORT 可覆盖默认端口。
            // 令牌读写失败同样降级（禁用 API、GUI 照常）而非阻断启动——
            // 一个权限异常的 token 文件不该把整个应用砖掉
            let token_path = app.path().app_data_dir()?.join("agent-token");
            let api_port = std::env::var("NOTERM_API_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(noterm_server::DEFAULT_PORT);
            match noterm_server::load_or_create_token(&token_path) {
                Ok(token) => {
                    let router = noterm_server::build_router(Arc::clone(&engine), token);
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = noterm_server::serve(router, api_port).await {
                            eprintln!("local API (127.0.0.1:{api_port}) failed to start: {e}");
                        }
                    });
                }
                Err(e) => {
                    eprintln!("local API disabled (token read/write failed: {e}); GUI features are unaffected")
                }
            }

            // 事件/日志广播 → 前端全局事件
            let event_rx = engine.subscribe_events();
            let config_rx = engine.subscribe_config_events();
            let log_rx = engine.subscribe_logs();
            let cli_rx = engine.subscribe_cli_events();
            let projects_rx = engine.subscribe_projects_changed();
            let event_handle = app.handle().clone();
            let config_handle = app.handle().clone();
            let log_handle = app.handle().clone();
            let cli_handle = app.handle().clone();
            let projects_handle = app.handle().clone();

            // GUI 与 Agent 共用配置：所有入口的增删改都通知主窗口重新读取列表。
            tauri::async_runtime::spawn(async move {
                let mut rx = projects_rx;
                while let Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) =
                    rx.recv().await
                {
                    let _ = projects_handle.emit("projects-changed", ());
                }
            });

            tauri::async_runtime::spawn(async move {
                let mut rx = event_rx;
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = event_handle.emit("service-event", &ev);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            eprintln!("event broadcast backlog, dropped {n}; the frontend self-heals via list_projects");
                            let _ = event_handle.emit("projects-changed", ());
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
            // 访问入口自动识别等配置变更 → 前端刷新对应项目
            tauri::async_runtime::spawn(async move {
                let mut rx = config_rx;
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = config_handle.emit("service-config", &ev);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            eprintln!("config event backlog, dropped {n}");
                            let _ = config_handle.emit("projects-changed", ());
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
            tauri::async_runtime::spawn(async move {
                let mut rx = log_rx;
                loop {
                    match rx.recv().await {
                        Ok(lg) => {
                            let _ = log_handle.emit("service-log", &lg);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            eprintln!("log broadcast backlog, dropped {n} lines")
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // CLI 清单变更（重扫/最新版写入/上报/人工层）→ 前端全量重拉
            tauri::async_runtime::spawn(async move {
                let mut rx = cli_rx;
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = cli_handle.emit("cli-event", &ev);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            eprintln!("CLI event backlog, dropped {n}; the frontend will refetch in full");
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // CLI 动作输出（更新/卸载/自定义命令的实时尾巴）：独立通道——
            // 输出块不该触发清单重拉；积压丢块由前端冷开时经 cli_action_log 补齐
            let cli_log_rx = engine.subscribe_cli_logs();
            let cli_log_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut rx = cli_log_rx;
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = cli_log_handle.emit("cli-action-log", &ev);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            eprintln!("CLI action output backlog, dropped {n} chunks; the persisted log still covers it")
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // 系统通知（P1）：状态"变为" Error（启动失败 / 崩溃）或进入 Running
            // （启动成功 / 自动恢复）时发系统级通知；持续停留的状态不重复打扰。
            let notify_engine = Arc::clone(&engine);
            let notify_handle = app.handle().clone();
            let notify_rx = engine.subscribe_events();
            tauri::async_runtime::spawn(async move {
                use noterm_engine::ServiceStatus;
                use tauri_plugin_notification::NotificationExt;

                enum Kind {
                    Started,
                    Recovered,
                    Failed,
                }

                let mut rx = notify_rx;
                let mut last: std::collections::HashMap<String, ServiceStatus> = Default::default();
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let prev = last.insert(ev.project_id.clone(), ev.state.status);
                            let kind = match (ev.state.status, prev) {
                                (ServiceStatus::Running, Some(ServiceStatus::Running)) => None,
                                (ServiceStatus::Running, _) => {
                                    Some(if prev == Some(ServiceStatus::Error) {
                                        Kind::Recovered
                                    } else {
                                        Kind::Started
                                    })
                                }
                                (ServiceStatus::Error, Some(ServiceStatus::Error)) => None,
                                (ServiceStatus::Error, _) => Some(Kind::Failed),
                                _ => None,
                            };
                            let Some(kind) = kind else {
                                continue;
                            };
                            let snapshot = notify_engine
                                .list()
                                .into_iter()
                                .find(|s| s.config.id == ev.project_id);
                            let name = snapshot
                                .as_ref()
                                .map(|s| s.config.name.clone())
                                .unwrap_or_else(|| ev.project_id.clone());
                            let url = snapshot.and_then(|s| s.config.url);
                            // 通知文案跟随界面语言（Rust 侧 locale 是唯一权威）
                            let en = notify_handle
                                .try_state::<Mutex<AppState>>()
                                .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).locale == "en")
                                .unwrap_or(false);
                            let (title, body) = match (kind, en) {
                                (Kind::Started, false) => (
                                    format!("NoTerm · {name} 已启动"),
                                    url.unwrap_or_else(|| "服务正常运行".to_string()),
                                ),
                                (Kind::Started, true) => (
                                    format!("NoTerm · {name} started"),
                                    url.unwrap_or_else(|| "Service is running".to_string()),
                                ),
                                (Kind::Recovered, false) => (
                                    format!("NoTerm · {name} 已自动恢复"),
                                    url.unwrap_or_else(|| "崩溃后已自动重启".to_string()),
                                ),
                                (Kind::Recovered, true) => (
                                    format!("NoTerm · {name} auto-recovered"),
                                    url.unwrap_or_else(|| {
                                        "Restarted automatically after a crash".to_string()
                                    }),
                                ),
                                (Kind::Failed, false) => {
                                    let phase = if prev == Some(ServiceStatus::Running) {
                                        "已崩溃退出"
                                    } else {
                                        "无法启动"
                                    };
                                    (
                                        format!("NoTerm · {name} {phase}"),
                                        ev.state
                                            .message
                                            .unwrap_or_else(|| "打开 NoTerm 查看详情".to_string()),
                                    )
                                }
                                (Kind::Failed, true) => {
                                    let phase = if prev == Some(ServiceStatus::Running) {
                                        "crashed"
                                    } else {
                                        "failed to start"
                                    };
                                    (
                                        format!("NoTerm · {name} {phase}"),
                                        ev.state
                                            .message
                                            .unwrap_or_else(|| {
                                                "Open NoTerm for details".to_string()
                                            }),
                                    )
                                }
                            };
                            let _ = notify_handle
                                .notification()
                                .builder()
                                .title(title)
                                .body(body)
                                .show();
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            eprintln!("notification event backlog, dropped {n}")
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // 开发/验收辅助：NOTERM_SEED_DEMO=1 时注入演示项目并自启。
            // 仅在显式设置该环境变量时生效，正式包不受影响。
            // 必须在系统通知任务订阅事件之后执行：广播通道只投递给已订阅者，
            // 提前自启的 Running 事件会错过通知（2026-09-14 实测踩过）。
            if std::env::var("NOTERM_SEED_DEMO").is_ok() {
                let demo = ProjectConfig {
                    id: "demo-http".into(),
                    name: "demo-http".into(),
                    note: None,
                    path: "/tmp".into(),
                    command: "python3 -m http.server 8123 --directory /tmp/noterm-demo".into(),
                    env: Default::default(),
                    url: Some("http://127.0.0.1:8123".into()),
                    url_auto: false,
                    no_ui: false,
                    restart: noterm_engine::RestartPolicy::Never,
                    tags: Vec::new(),
                    stacks: Vec::new(),
                };
                let e2 = engine.clone();
                tauri::async_runtime::block_on(async move {
                    let _id = match e2.add_project(demo).await {
                        Ok(id) => id,
                        Err(_) => return, // 已存在则跳过
                    };
                    let _ = e2.start("demo-http", noterm_engine::Actor::System).await;
                });
                // 演示 CLI 工具（demo: 前缀键，跨真实扫描保留）：
                // 全来源/状态/多 bin/归因形态各一，供工具域与二期动作验收
                engine.seed_cli_demo();
            } else {
                // 无 env 的会话（含正式包）：首扫前清掉历史验收会话烙进
                // cli-cache.json 的 demo: 前缀假条目——演示条目只在带 env 的
                // 会话存在，不能永久混进真实清单（2026-09-28 真机踩过）。
                // 缓存层与内存态都清；无 demo 条目时幂等不动档。
                engine.purge_cli_demo();
            }

            // 退出清理：Ctrl+C（SIGINT）/ kill（SIGTERM）时先停掉全部托管服务再退出，
            // 防止孤儿进程继续占用端口；正常退出（Cmd+Q）走下方 RunEvent::ExitRequested。
            // 走 halt_all（只发信号不等终态）——stop_all 的终态确认最多再拖 5s，
            // 曾把退出卡到 ~9s 无响应
            let shutdown_engine = Arc::clone(&engine);
            tauri::async_runtime::spawn(async move {
                use tokio::signal::unix::{SignalKind, signal};
                let mut term = match signal(SignalKind::terminate()) {
                    Ok(t) => t,
                    Err(_) => return,
                };
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
                eprintln!("exit signal received: stopping all managed services…");
                shutdown_engine.halt_all().await;
                std::process::exit(0);
            });

            app.manage(Mutex::new(AppState {
                engine,
                token_path,
                api_port,
                locale,
                terminal,
            }));

            // 托盘（菜单栏常驻）：聚合运行状态 + 单项目启停/打开。
            // 放在 manage 之后，首次 rebuild 才能读到 AppState。
            {
                // 专用模板图（黑形 + alpha，icons/tray.png）：模板渲染下颜色由
                // 系统按菜单栏明暗自动着色，比应用彩图剪影更干净
                let icon = tauri::include_image!("icons/tray.png");
                tauri::tray::TrayIconBuilder::with_id(tray::TRAY_ID)
                    .icon(icon)
                    // macOS 菜单栏模板渲染（单色自适应明暗模式）
                    .icon_as_template(true)
                    .show_menu_on_left_click(true)
                    .on_menu_event(tray::handle_menu_event)
                    .build(app)?;
                tray::rebuild(app.handle())?;
            }

            // 托盘菜单重建：状态事件 + 项目集合结构事件（增/删/改）合并驱动，
            // 一轮只重建一次，避免同帧多事件连续刷菜单。
            {
                let engine = Arc::clone(&engine_state);
                let mut events = engine.subscribe_events();
                let mut structural = engine.subscribe_projects_changed();
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    use tokio::sync::broadcast::error::RecvError;
                    loop {
                        tokio::select! {
                            r = events.recv() => {
                                if let Err(RecvError::Lagged(n)) = r {
                                    eprintln!("tray status event backlog, dropped {n}")
                                }
                                if matches!(r, Err(RecvError::Closed)) {
                                    break;
                                }
                            }
                            r = structural.recv() => {
                                if let Err(RecvError::Lagged(n)) = r {
                                    eprintln!("tray structural event backlog, dropped {n}")
                                }
                                if matches!(r, Err(RecvError::Closed)) {
                                    break;
                                }
                            }
                        }
                        while events.try_recv().is_ok() {}
                        while structural.try_recv().is_ok() {}
                        let _ = tray::rebuild(&handle);
                    }
                });
            }

            // 红绿灯自愈的启动补刀：首帧绘制可能早于 macOS 的标题栏重排，
            // 延迟各补一次强制重绘，确保 inset 在启动路径上也生效
            #[cfg(target_os = "macos")]
            if let Some(main) = app.get_webview_window("main") {
                for delay_ms in [600u64, 2000u64] {
                    let main = main.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                        force_content_redraw(main.ns_view().unwrap_or(std::ptr::null_mut()));
                    });
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            engine_info,
            detect_project_command,
            detect_subprojects,
            read_accent_color,
            list_projects,
            add_project,
            update_project,
            remove_project,
            start_service,
            stop_service,
            restart_service,
            tail_logs,
            clear_project_logs,
            live_detail,
            path_is_dir,
            mcp_info,
            open_settings,
            set_locale,
            get_locale,
            get_network_settings,
            set_network_settings,
            test_proxy,
            restart_running_services,
            terminal_list,
            terminal_open,
            terminal_set_default,
            reduce_transparency,
            cli_snapshot,
            cli_rescan,
            cli_check_updates,
            cli_set_user,
            cli_run_action,
            cli_fetch_help,
            cli_run_user_command,
            cli_action_log,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| match event {
            tauri::RunEvent::Reopen { .. } => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            // 正常退出（Cmd+Q 等）：进程结束前停掉全部托管服务，避免孤儿。
            // halt_all 只发信号不等终态（宽限 1.5s 后 SIGKILL），退出不被拖住
            tauri::RunEvent::ExitRequested { .. } => {
                let engine = app
                    .try_state::<Mutex<AppState>>()
                    .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).engine.clone());
                if let Some(engine) = engine {
                    eprintln!("app exiting: stopping all managed services…");
                    tauri::async_runtime::block_on(engine.halt_all());
                }
            }
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// staged copy 原子落位（2026-10-09 分发定稿）：内容落对、0o755、
    /// tmp 不残留；幂等重跑同结果；create_dir_all 兜住目录缺位
    #[test]
    fn stage_file_atomic_writes_content_and_perms() {
        let dir = std::env::temp_dir().join(format!("nt-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src.bin");
        let dst = dir.join("nested").join("bin").join("noterm-mcp");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&src, b"#!/bin/sh\necho v2\n").unwrap();

        stage_file_atomic(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"#!/bin/sh\necho v2\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&dst).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "可执行位必须随拷贝落上");
        }
        assert!(
            !dir.join("nested/bin/noterm-mcp.tmp").exists(),
            "tmp 不残留"
        );

        // 覆盖已有 staged（应用升级路径）：内容替换、依旧原子无 tmp 残留
        std::fs::write(&src, b"#!/bin/sh\necho v3\n").unwrap();
        stage_file_atomic(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"#!/bin/sh\necho v3\n");
        assert!(!dir.join("nested/bin/noterm-mcp.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
