//! Tauri command layer for the CLI tool inventory domain.
//!
//! Follows lib.rs's single-authority principle: everything goes through
//! the Engine instance inside the GUI process; latest-version queries
//! (the only networking) go through noterm-server's registry layer, and
//! results are still written back into the engine.

use std::sync::{Arc, Mutex};

use noterm_engine::{CliSnapshot, CliUserPatch};

use crate::{AppState, CmdError, CmdResult, engine_of};

/// Inventory snapshot (manual-layer merge and status computation
/// included; the frontend no longer computes status itself)
#[tauri::command]
pub fn cli_snapshot(state: tauri::State<'_, Mutex<AppState>>) -> CliSnapshot {
    engine_of(&state).cli_snapshot()
}

/// Trigger a background rescan (reentrancy-guarded; results arrive via
/// the cli-event global event). Returns false when a scan is already
/// running.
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

/// Process-wide shared registry instance (connection-pool reuse;
/// `from_env` construction is already panic-free). Creating a client per
/// command would throw away keep-alive and redo TLS handshakes, and a
/// panic at the construction point would leave the async command's
/// promise pending forever — this closes both problems at once.
static REGISTRY: std::sync::OnceLock<Arc<noterm_server::cli_registry::Registry>> =
    std::sync::OnceLock::new();

fn shared_registry() -> Arc<noterm_server::cli_registry::Registry> {
    Arc::clone(REGISTRY.get_or_init(|| Arc::new(noterm_server::cli_registry::Registry::from_env())))
}

/// Query tools' latest versions (registry → engine set_latest → cli-event
/// push). Passing `key` checks a single tool (card/detail entry); the
/// default checks all (the TitleBar global ⟳). Fire-and-forget async;
/// networking exists only in this command and the server endpoints.
#[tauri::command]
pub async fn cli_check_updates(
    state: tauri::State<'_, Mutex<AppState>>,
    key: Option<String>,
) -> CmdResult<()> {
    let engine = engine_of(&state);
    let registry = shared_registry();
    let keys = key.map(|k| vec![k]);
    tauri::async_runtime::spawn(async move {
        // GUI manual checks are not throttled (clear user intent); only
        // the HTTP/agent entries go through TTL throttling
        noterm_server::check_latest_once(&engine, &registry, keys.as_deref(), true).await;
    });
    Ok(())
}

/// Manual-layer writes (attribution fix/note/ignore/pin) — GUI-only
/// entry; Agents have no right to overwrite it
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

/// Data source for the detail page's "subcommands" card: fetch `--help`
/// on demand, parse the subcommands, and cache them in the engine
/// (results flow back via cli-event and the card appears). Read-only in
/// nature but it spawns child processes, so still GUI-only.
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

/// Run a tool action (update/uninstall/standalone-tool delete) — **GUI
/// entry only** (permission red line: no HTTP/MCP endpoint, so a
/// prompt-injected Agent cannot silently modify the system; delete above
/// all — destructive actions get no second entry point). Async: progress
/// flows back via cli-event (the snapshot's running_actions), and result
/// errors reject here into a frontend toast.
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

/// Run a manual-layer custom command (check/upgrade) — **GUI entry only**
/// (same permission red line as update/uninstall). check: a version
/// parsed from the output is written to latest to drive the state machine
/// and returned as a human-readable toast; update: the engine rescans
/// automatically on success.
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
