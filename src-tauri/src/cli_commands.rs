//! CLI 工具清单域的 Tauri 命令层。
//!
//! 遵循 lib.rs 的状态权威源原则：全部经 GUI 进程内的 Engine 实例；
//! 最新版查询（联网）走 noterm-server 的注册表层，结果仍写回引擎。

use std::sync::{Arc, Mutex};

use noterm_engine::{CliSnapshot, CliUserPatch};

use crate::{AppState, CmdError, CmdResult, engine_of};

/// 清单快照（含人工层合并与状态计算；前端不再自算状态）
#[tauri::command]
pub fn cli_snapshot(state: tauri::State<'_, Mutex<AppState>>) -> CliSnapshot {
    engine_of(&state).cli_snapshot()
}

/// 触发一次后台重扫（防重入；结果经 cli-event 全局事件推送）。
/// 返回 false = 已有扫描在进行。
#[tauri::command]
pub async fn cli_rescan(state: tauri::State<'_, Mutex<AppState>>) -> CmdResult<bool> {
    let engine = engine_of(&state);
    if engine.cli_scanning() {
        return Ok(false);
    }
    tauri::async_runtime::spawn(async move {
        engine.run_cli_scan().await;
    });
    Ok(true)
}

/// 全进程共享的注册表实例（连接池复用；`from_env` 构造已 panic-free）。
/// 每次命令新建 client 会丢弃 keep-alive 反复 TLS 握手，且构造点一旦
/// panic 会让异步命令的 promise 永远挂起——这里两个问题一起关掉。
static REGISTRY: std::sync::OnceLock<Arc<noterm_server::cli_registry::Registry>> =
    std::sync::OnceLock::new();

fn shared_registry() -> Arc<noterm_server::cli_registry::Registry> {
    Arc::clone(REGISTRY.get_or_init(|| Arc::new(noterm_server::cli_registry::Registry::from_env())))
}

/// 查询工具的最新版本（注册表 → 引擎 set_latest → cli-event 推送）。
/// 传 `key` 只查单个工具（卡片/详情入口），缺省查全部（TitleBar 全局 ⟳）。
/// 异步触发即返回；网络只在此命令与 server 端点两处出现。
#[tauri::command]
pub async fn cli_check_updates(
    state: tauri::State<'_, Mutex<AppState>>,
    key: Option<String>,
) -> CmdResult<()> {
    let engine = engine_of(&state);
    let registry = shared_registry();
    let keys = key.map(|k| vec![k]);
    tauri::async_runtime::spawn(async move {
        // GUI 手动检查不节流（用户意图明确）；HTTP/agent 入口才走 TTL 节流
        noterm_server::check_latest_once(&engine, &registry, keys.as_deref(), true).await;
    });
    Ok(())
}

/// 人工层写入（归因修正/备注/忽略/置顶）——仅 GUI 有此入口，Agent 无权改写
#[tauri::command]
pub fn cli_set_user(
    state: tauri::State<'_, Mutex<AppState>>,
    key: String,
    patch: CliUserPatch,
) -> CmdResult<()> {
    if engine_of(&state).cli_set_user(&key, patch) {
        Ok(())
    } else {
        Err(CmdError::coded("tool_not_found"))
    }
}

/// 详情页"子命令"卡的数据源：按需抓 `--help` 解析子命令并缓存进引擎
///（结果经 cli-event 回流，卡片随后出现）。读性质但起子进程，仍仅 GUI 入口。
#[tauri::command]
pub async fn cli_fetch_help(
    state: tauri::State<'_, Mutex<AppState>>,
    key: String,
) -> CmdResult<String> {
    let engine = engine_of(&state);
    let e = std::sync::Arc::clone(&engine);
    let (tx, rx) = tokio::sync::oneshot::channel();
    tauri::async_runtime::spawn(async move {
        let _ = tx.send(e.run_cli_help(&key).await);
    });
    match rx.await {
        Ok(Ok(cmds)) => Ok(cmds),
        Ok(Err(msg)) => Err(msg.into()),
        Err(_) => Err(CmdError::coded("task_aborted")),
    }
}

/// 执行工具动作（更新/卸载/独立工具删除）——**仅 GUI 入口**（权限红线：
/// 无 HTTP/MCP 端点，防提示注入后 Agent 静默改系统；删除尤其如此——破坏性
/// 动作不设第二入口）。异步执行：进度经 cli-event 回流（快照
/// running_actions），结果错误经此处 reject 回前端 toast。
#[tauri::command]
pub async fn cli_run_action(
    state: tauri::State<'_, Mutex<AppState>>,
    key: String,
    action: String,
) -> CmdResult<()> {
    let action = match action.as_str() {
        "update" => noterm_engine::cli::action::CliAction::Update,
        "uninstall" => noterm_engine::cli::action::CliAction::Uninstall,
        "remove" => noterm_engine::cli::action::CliAction::Remove,
        other => return Err(CmdError::coded_detail("unknown_action", other)),
    };
    let engine = engine_of(&state);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let e = std::sync::Arc::clone(&engine);
    tauri::async_runtime::spawn(async move {
        let res = e.run_cli_action(&key, action).await;
        let _ = tx.send(res);
    });
    match rx.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(msg)) => Err(msg.into()),
        Err(_) => Err(CmdError::coded("task_aborted")),
    }
}

/// 执行人工层自定义命令（检查/升级，二期）——**仅 GUI 入口**（权限红线同
/// 更新/卸载）。check：输出解析出版本号写入 latest 驱动状态机，返回给人话
/// toast；update：成功后引擎自动重扫。
#[tauri::command]
pub async fn cli_run_user_command(
    state: tauri::State<'_, Mutex<AppState>>,
    key: String,
    kind: String,
) -> CmdResult<String> {
    let check = match kind.as_str() {
        "check" => true,
        "update" => false,
        other => return Err(CmdError::coded_detail("unknown_command_kind", other)),
    };
    let engine = engine_of(&state);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let e = std::sync::Arc::clone(&engine);
    tauri::async_runtime::spawn(async move {
        let res = e.run_cli_user_command(&key, check).await;
        let _ = tx.send(res);
    });
    match rx.await {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(msg)) => Err(msg.into()),
        Err(_) => Err(CmdError::coded("task_aborted")),
    }
}
