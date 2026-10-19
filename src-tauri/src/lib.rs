//! Tauri shell layer: exposes noterm-engine as frontend commands and
//! forwards engine events as global events.
//!
//! Single-source-of-truth principle: the Engine instance inside the GUI
//! process is the only source of truth (`noterm-mcp` is a thin client that
//! talks to this same instance over local HTTP).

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

/// Default UI language for tray menu copy (follows the frontend settings
/// page; persisted to a locale file in the app data dir)
pub const DEFAULT_LOCALE: &str = "zh";

/// Managed app state. Command entry points clone the Arc and release the
/// lock before awaiting, so no guard is ever held across an await.
pub struct AppState {
    pub engine: Arc<Engine>,
    /// Path of the persisted token file (0600); shown on the settings page
    /// for access info
    pub token_path: std::path::PathBuf,
    /// Local API port (NOTERM_API_PORT overrides the default)
    pub api_port: u16,
    /// UI language (zh / en); tray menu copy follows it
    pub locale: String,
    /// Default terminal id (must be in the terminal module's candidate
    /// whitelist; used by the "open in terminal" action)
    pub terminal: String,
}

fn engine_of(state: &tauri::State<'_, Mutex<AppState>>) -> Arc<Engine> {
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .engine
        .clone()
}

/// Structured command-layer error: code = closed-set machine code (the
/// frontend's i18n key errors.<code>), detail = technical detail
/// interpolated as `{detail}`, hint = optional network cause code (the
/// frontend additionally shows errors.hints.<code>). The frontend
/// localizes toasts/error bars from these instead of dumping raw engine
/// detail strings into the UI. The HTTP/MCP side is unaffected: the
/// server returns the English Display string directly (Agent-facing
/// wording).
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

    /// Semantic error without technical detail (bare code)
    fn coded(code: &str) -> Self {
        Self {
            code: code.into(),
            detail: String::new(),
            hint: None,
        }
    }

    /// Semantic error with technical detail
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

/// "Open existing project" flow: infer the start command from the
/// directory's manifest/entry files (returns None when nothing is
/// recognized, leaving it for the user to fill in)
#[tauri::command]
fn detect_project_command(path: String) -> Option<DetectedCommand> {
    noterm_engine::manifest::detect_command(std::path::Path::new(&path))
}

/// Container directory: scan a single level to list runnable sub-project
/// candidates for the user to pick and import
#[tauri::command]
fn detect_subprojects(path: String) -> Vec<DetectedCommand> {
    noterm_engine::manifest::detect_subprojects(std::path::Path::new(&path))
}

/// System accent color (System Settings → Appearance): read the global
/// preference and map it to a hex value.
/// AppleAccentColor: 0 red / 1 orange / 2 yellow / 3 green / 4 blue /
/// 5 purple / 6 pink; -1 or unset (multicolor) → check
/// AppleAquaColorVariant (6 = graphite); anything else falls back to the
/// default blue. Called once by the frontend at startup; no live watching.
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
                "#8E8E93" // graphite
            } else {
                return None; // multicolor / unset: keep the app's default blue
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

/// Live-health backfill for the detail page's right pane: resource sample
/// ring / process tree / probe ring / recent events. History lives in the
/// engine; the frontend polls this same command every 3s, so switching
/// tabs keeps the curves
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

/// Drag-drop target validation: whether the path is a directory
#[tauri::command]
fn path_is_dir(path: String) -> bool {
    std::path::Path::new(&path).is_dir()
}

/// MCP access info shown on the settings page: port, token, and the
/// noterm-mcp binary path. bin_path prefers the staged copy's stable path
/// (under the app data dir's bin/, invariant across app updates/moves/
/// translocation — configure the Agent once and it keeps working); when
/// staging is absent it falls back to the bundle-derived path and reports
/// bin_ready=false so the settings page can show a human explanation
/// instead of a bogus path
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

/// Destination path of the staged copy (app data dir bin/noterm-mcp — a
/// distribution-contract path that must not change once published; see
/// the vault iteration doc "noterm-mcp分发-规划")
fn mcp_staged_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("bin").join("noterm-mcp"))
}

/// Atomically stage a file (tmp + rename + 0o755): rename is an atomic
/// replace within the same filesystem, and the running old copy keeps
/// holding the old inode per Unix convention; tmp is cleaned up on
/// failure. Kept as a pure standalone function for unit testing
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

/// MCP distribution staged copy: at startup, copy noterm-mcp into the
/// app data dir's bin/ — that path is stable across app updates/moves/
/// translocation, so configuring the Agent once lasts forever; files the
/// app writes itself carry no quarantine attribute (zero extra approval
/// steps under ad-hoc distribution). Source candidates, by priority:
/// next to the exe (packaged builds put the externalBin in
/// Contents/MacOS/; dev builds happen to be the same-flavor build in
/// target/debug), then ../release/ (the pnpm build:mcp artifact in dev).
/// Skipped when the bytes are identical; otherwise replaced atomically.
/// Any failure degrades silently: mcp_info reports bin_ready=false and
/// the settings page explains it in plain language; startup is never
/// blocked, and a missing source never deletes the existing staged copy
/// (the old version stays usable until the next successful refresh)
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

/// Open the standalone settings window (settings.html). Singleton
/// semantics: the window is statically defined in tauri.conf (visible:
/// false — created at startup, state persists), and closing goes through
/// the global CloseRequested → hide-without-destroy — reopening is just
/// show + bring-to-front, matching the instant-open convention of macOS
/// settings windows. Shared by ⌘, (the menu event routed through the
/// frontend) and the toolbar entry
#[tauri::command]
fn open_settings(app: tauri::AppHandle) -> CmdResult<()> {
    let window = app
        .get_webview_window("settings")
        .ok_or_else(|| CmdError::coded("settings_window_missing"))?;
    // While minimized, show/set_focus does not restore the window —
    // unminimize first to bring it back
    let _ = window.unminimize();
    window.show().map_err(|e| CmdError::raw(e.to_string()))?;
    window
        .set_focus()
        .map_err(|e| CmdError::raw(e.to_string()))?;
    Ok(())
}

/// Frontend language-switch sync: persist to the app data dir (survives
/// restarts) and rebuild the localized tray menu copy immediately
#[tauri::command]
fn set_locale(
    app: tauri::AppHandle,
    state: tauri::State<'_, Mutex<AppState>>,
    locale: String,
) -> CmdResult<()> {
    // Only zh/en exist today; unknown values normalize to zh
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
    // Two places carry localized copy: the tray menu and the system menu
    // bar (custom items in the App/View groups). Rebuilding only the tray
    // would leave the menu bar stuck in the old language until restart
    tray::rebuild(&app).map_err(|e| CmdError::raw(e.to_string()))?;
    menu::build_and_set(&app, &locale).map_err(|e| CmdError::raw(e.to_string()))?;
    Ok(())
}

/// Currently persisted UI language. The frontend reads it back at startup
/// to reconcile (i18n.ts initI18n): this file is the single authority and
/// localStorage is only a first-paint cache — the frontend never pushes
/// back, so the two stores cannot disagree (which once left the menu bar
/// and the UI in different languages)
#[tauri::command]
fn get_locale(state: tauri::State<'_, Mutex<AppState>>) -> String {
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .locale
        .clone()
}

// ---------- Network proxy (Settings → Network) ----------

/// View for the settings page's network section: full config + effective
/// source/address (credentials stripped) + each Auto source's own
/// detection result (transparency rows). Displayed addresses are
/// diagnostics only; credentials are never echoed back (iron rule:
/// tokens live only in process environments)
#[derive(serde::Serialize)]
struct NetworkSettingsView {
    config: noterm_engine::proxy::NetworkConfig,
    effective_source: noterm_engine::ProxySource,
    effective_address: Option<String>,
    /// Auto transparency: the addresses detected from terminal env vars /
    /// the macOS system proxy respectively (None = unset)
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

/// Save the network config (mode/bypass list/service toggle): validate →
/// normalize → persist to network.json → apply immediately to the engine
/// global (subsequent spawns and version checks use the new value; the
/// registry client hot-rebuilds by signature) → broadcast the event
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
    // Bypass entry normalization: trim, reject entries containing commas
    // or whitespace (the list itself is comma-joined into no_proxy, so a
    // comma inside an entry would split into bogus entries), dedupe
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

/// Test connection: perform one real handshake against the candidate mode
/// (saved or not) and return elapsed time / failure reason. Failure
/// reasons are credential-stripped on the engine side; the probe target
/// is the brew version data source (the route that hurts most when
/// direct)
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

/// Restart all running services in one batch (the "restart N services"
/// shortcut after a network settings change)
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

/// Archived output of a tool's most recent action (backfills the detail
/// page's "action output" card on cold open)
#[tauri::command]
fn cli_action_log(
    state: tauri::State<'_, Mutex<AppState>>,
    key: String,
) -> Option<noterm_engine::cli::CliActionLog> {
    engine_of(&state).cli_action_log(&key)
}

// ---------- Terminal integration (terminal.rs; GUI-only actions, see the module header) ----------

/// Data source for the settings page's "Terminal" dropdown: detected
/// terminals + the current default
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

/// Open a directory in the default terminal (project working dir / tool
/// binary dir — directory semantics)
#[tauri::command]
async fn terminal_open(state: tauri::State<'_, Mutex<AppState>>, dir: String) -> CmdResult<()> {
    // The persisted terminal may have been uninstalled: normalize again
    // at execution time; unknown values fall back to Terminal
    let term = terminal::normalize(&state.lock().unwrap_or_else(|e| e.into_inner()).terminal);
    terminal::open_in(&term, std::path::Path::new(&dir)).await
}

/// Set the default terminal (persisted to app-data/terminal, effective
/// immediately; unknown ids rejected)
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

/// One-time migration of the legacy identifier (run.noterm.app)
/// directories; see the comment at the setup call site. Archives
/// (projects.json / locale / agent-token) move into the new identifier's
/// data dir and then the old dir is removed; the old-id dirs under
/// WebKit / Caches are id-derived system cache state and are simply
/// deleted.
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
                // Skip when the destination already exists (newer data):
                // never overwrite anything in the new dir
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

/// Traffic-light position self-healing (macOS): force a tao content view
/// redraw. tao re-applies trafficLightPosition in its own view's drawRect
/// (see tao view.rs draw_rect), but after macOS relayouts the title bar
/// (hide/show, activation switches, …) that drawRect is not triggered
/// again, so the buttons stay stuck at the relaid-out default top-left
/// position. setNeedsDisplay makes tao immediately run one more layout
/// pass.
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

/// Whether the system accessibility "reduce transparency" setting is on
/// (macOS 10.10+). When on, vibrancy is removed and the frontend
/// downgrades translucent backgrounds to solid colors — the user
/// explicitly asked for less compositing cost and visual transparency.
/// The CSS media query (prefers-reduced-transparency) requires Safari
/// 17's WKWebView, which the macOS 13 baseline cannot rely on, so read
/// NSWorkspace directly.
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

/// Apply/remove window vibrancy per the setting (the frontend's
/// solid-color fallback is handled by a CSS class)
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

/// Initial-value query at frontend startup (change events fire only on
/// flips; the frontend must not stay stuck on a stale value if it misses
/// the first one)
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
        // The single-instance guard must be registered first: a second
        // instance activates the existing window and exits immediately
        // without entering setup — otherwise it would race to adopt/
        // interleave-write the same archive via Engine::load
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                // Relaunch brings back the main window: while minimized,
                // show/set_focus does not restore the icon — unminimize first
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        // macOS convention: the red close button only hides the window
        // (the app stays in the Dock and service supervision continues);
        // clicking the Dock icon restores it via RunEvent::Reopen; Cmd+Q
        // still fully quits
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                let _ = window.hide();
                api.prevent_close();
            }
            // Traffic-light self-healing: macOS relayouts the title bar on
            // hide/show, focus loss, etc. and pushes the buttons back to
            // the default top-left spot; tao applies trafficLightPosition
            // only when its own content view redraws and does not follow
            // the relayout — piggyback on these events to force a redraw
            // so the inset takes effect again
            tauri::WindowEvent::Focused(_) | tauri::WindowEvent::Resized(_) => {
                #[cfg(target_os = "macos")]
                force_content_redraw(window.ns_view().unwrap_or(std::ptr::null_mut()));
            }
            _ => {}
        })
        .setup(|app| {
            // The legacy identifier (run.noterm.app) ends with .app: the
            // data dirs Tauri names after it (same-named dirs under
            // Application Support / WebKit / Caches) look like app bundles
            // to LaunchServices and get registered as ghost bundles that
            // fight the real app for the notification delivery identity —
            // the root cause of silently dead system notifications in
            // packaged builds. After the id change, archives must be moved
            // out and the old dirs deleted so LS has nothing to claim (see
            // the AGENTS.md known pitfalls). Must run before all other
            // initialization.
            migrate_legacy_identifier_dirs(app);
            // MCP distribution staged copy: the earlier it lands the
            // better (an Agent may configure MCP before the user ever
            // opens the settings page); failures degrade silently and
            // never block startup
            stage_mcp_binary(app.handle());

            // Notification delivery identity: mac-notification-sys's
            // internal default lookup always fails and falls back to
            // com.apple.Terminal (in dev, notifications get the Terminal
            // icon). After declaring this app's identity explicitly,
            // LaunchServices must be able to resolve the id — in dev via
            // the icon-shell app (~/Applications/NoTerm-dev-icon.app, see
            // the AGENTS.md known pitfalls); once a packaged build is
            // installed, the real app takes over. Must be called before
            // the first notification, exactly once for the whole process.
            if let Err(e) = mac_notification_sys::set_application(&app.config().identifier) {
                eprintln!("notification identity not set; notifications will show the Terminal icon (fix notes in AGENTS.md known pitfalls): {e}");
            }

            // Engine state persists to the app data dir:
            // ~/Library/Application Support/run.noterm.desktop/
            let data_dir = app.path().app_data_dir()?;
            let store_path = data_dir.join("projects.json");
            // Log persistence: logs/<project_id>.log (capped at 1MB,
            // compacted by truncating half); reloaded into the in-memory
            // ring at startup
            let engine = Arc::new(Engine::load_with_logs(store_path, data_dir.join("logs")));

            // UI language: restored from the app data dir (persisted by
            // set_locale); defaults to zh
            let locale = std::fs::read_to_string(data_dir.join("locale"))
                .map(|l| l.trim().to_string())
                .unwrap_or_default();
            let locale = if locale == "en" { "en" } else { "zh" }.to_string();

            // Default terminal: persisted the same bare-file way (written
            // by terminal_set_default); the persisted terminal may be
            // uninstalled, so normalize against the candidate whitelist on
            // read — unknown values fall back to Terminal
            let terminal = std::fs::read_to_string(data_dir.join("terminal"))
                .map(|t| terminal::normalize(t.trim()))
                .unwrap_or_else(|_| "Terminal".to_string());

            // Network proxy config (Settings → Network): restore into the
            // engine global — background scans/version checks/CLI
            // actions/service proxy injection all read it; defaults to
            // Auto (terminal-env semantics). Old archives (a single mode
            // field) stay compatible via serde defaults on the new fields;
            // a malformed archive (hand-edited network.json) fails serde
            // and falls back to defaults without blocking startup
            if let Some(config) = std::fs::read_to_string(data_dir.join("network.json"))
                .ok()
                .and_then(|text| {
                    serde_json::from_str::<noterm_engine::proxy::NetworkConfig>(&text).ok()
                })
            {
                noterm_engine::proxy::set_config(config);
            }

            // Exit cleanup and the tray event loop still need engine
            // references: clone the Arcs before manage
            let engine_state = Arc::clone(&engine);

            // Adoption watchdog: verify surviving process groups and
            // settle the state back to stopped when an adopted process
            // dies
            tauri::async_runtime::spawn(Arc::clone(&engine).run_adopt_watch());
            // First background CLI inventory scan (never blocks startup;
            // reentrancy-guarded internally)
            tauri::async_runtime::spawn(Arc::clone(&engine).run_cli_scan());
            // Live-health watch tasks: resource sampling / access probing
            // / archiving engine-autonomous behavior
            tauri::async_runtime::spawn(Arc::clone(&engine).run_metrics_watch());

            // App menu bar (macOS): App/Edit/View/Window groups; custom
            // items are forwarded to the frontend for dispatch
            if let Err(e) = menu::build_and_set(app.handle(), &locale) {
                eprintln!("menu bar build failed: {e}");
            }
            {
                let handle = app.handle().clone();
                app.on_menu_event(move |_app, event| menu::on_menu_event(&handle, &event));
            }

            // Vibrancy material (macOS): sidebar material + transparent
            // window (the CSS side pairs it with a translucent
            // background). Failures degrade silently to a solid window.
            // When the system accessibility "reduce transparency"
            // setting is on, no material is applied, and the setting is
            // watched continuously: on flip, vibrancy is removed/restored
            // and broadcast to the frontend (a CSS class downgrades the
            // translucent background to solid in sync). Polling rather
            // than a notification center: reading one bool is negligible
            // and avoids the block2/notification-center native bridge.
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

            // Local HTTP API: the Engine inside the GUI process is the
            // single state authority; Agents / curl / noterm-mcp drive the
            // same instance via the 127.0.0.1 API. The token is persisted
            // in the app data dir (0600) and stays stable across restarts;
            // a port bind failure only degrades to a log line and leaves
            // GUI features untouched. NOTERM_API_PORT overrides the
            // default port. Token read/write failures degrade the same way
            // (API disabled, GUI continues) instead of blocking startup —
            // a token file with odd permissions must not brick the whole
            // app.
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

            // Event/log broadcasts → frontend global events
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

            // GUI and Agent share the config: adds/removes/edits from any
            // entry point notify the main window to refetch the list.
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
            // Config changes such as access-URL auto-detection →
            // frontend refreshes the affected project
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

            // CLI inventory changes (rescan/latest-version writes/reports/
            // manual layer) → frontend refetches in full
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

            // CLI action output (the live tail of updates/uninstalls/
            // custom commands): a separate channel — output chunks must
            // not trigger inventory refetches; chunks dropped under
            // backlog are backfilled on cold open via cli_action_log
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

            // System notifications (P1): fire when the status "becomes"
            // Error (start failure / crash) or enters Running (successful
            // start / auto-recovery); a status that merely persists does
            // not re-notify.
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
                            // Notification copy follows the UI language
                            // (the Rust-side locale is the single authority)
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

            // Dev/acceptance helper: NOTERM_SEED_DEMO=1 injects a demo
            // project and starts it. Only active when that env var is
            // explicitly set; packaged builds are unaffected. Must run
            // after the notification task subscribes: broadcast channels
            // deliver only to already-subscribed consumers, so the Running
            // event of an earlier auto-start would miss its notification
            // (verified the hard way).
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
                        Err(_) => return, // already exists — skip
                    };
                    let _ = e2.start("demo-http", noterm_engine::Actor::System).await;
                });
                // Demo CLI tools (demo:-prefixed keys, kept across real
                // scans): one of each source/status/multi-bin/attribution
                // shape, for tool-domain and action acceptance testing
                engine.seed_cli_demo();
            } else {
                // Sessions without the env var (including packaged
                // builds): purge the demo:-prefixed fake entries that past
                // acceptance sessions branded into cli-cache.json — demo
                // entries exist only in env-carrying sessions and must not
                // pollute the real inventory forever (hit on a real
                // machine once). Both the cache layer and in-memory state
                // are purged; a no-op when no demo entries exist.
                engine.purge_cli_demo();
            }

            // Exit cleanup: on Ctrl+C (SIGINT) / kill (SIGTERM), stop all
            // managed services before exiting so no orphan keeps holding
            // ports; normal exit (Cmd+Q) goes through RunEvent::
            // ExitRequested below. Uses halt_all (signals only, no waiting
            // for terminal states) — stop_all's terminal-state
            // confirmation can add up to 5s more and once hung exit for
            // ~9s unresponsive.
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

            // Tray (persistent menu-bar item): aggregated run status +
            // per-project start/stop/open. Registered after manage so the
            // first rebuild can read AppState.
            {
                // Dedicated template image (black shape + alpha,
                // icons/tray.png): under template rendering the system
                // colors it automatically for the menu bar's light/dark
                // mode — cleaner than a silhouette of the colorful app
                // icon
                let icon = tauri::include_image!("icons/tray.png");
                tauri::tray::TrayIconBuilder::with_id(tray::TRAY_ID)
                    .icon(icon)
                    // macOS menu-bar template rendering (monochrome, adapts
                    // to light/dark mode)
                    .icon_as_template(true)
                    .show_menu_on_left_click(true)
                    .on_menu_event(tray::handle_menu_event)
                    .build(app)?;
                tray::rebuild(app.handle())?;
            }

            // Tray menu rebuild: coalesces status events and project-set
            // structural events (add/remove/edit); at most one rebuild per
            // round, so a burst of same-frame events does not thrash the
            // menu.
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

            // Startup follow-up for traffic-light self-healing: the first
            // frame may paint before macOS's title-bar relayout; force an
            // extra redraw at each delayed tick so the inset also takes
            // effect on the startup path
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
            // Normal exit (Cmd+Q etc.): stop all managed services before
            // the process ends to avoid orphans. halt_all only signals
            // without waiting for terminal states (SIGKILL after a 1.5s
            // grace), so exit is never dragged out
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

    /// Atomic staged-copy placement: correct content, 0o755, no leftover
    /// tmp; idempotent on rerun; create_dir_all covers missing
    /// directories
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
            assert_eq!(
                mode & 0o777,
                0o755,
                "the executable bit must be set by the copy"
            );
        }
        assert!(
            !dir.join("nested/bin/noterm-mcp.tmp").exists(),
            "no tmp file left behind"
        );

        // Overwrite an existing staged copy (app upgrade path): content
        // replaced, still atomic, no tmp leftover
        std::fs::write(&src, b"#!/bin/sh\necho v3\n").unwrap();
        stage_file_atomic(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"#!/bin/sh\necho v3\n");
        assert!(!dir.join("nested/bin/noterm-mcp.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
