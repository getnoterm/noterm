//! Persistent tray (macOS menu bar): one row per project, status and
//! actions close at hand.
//!
//! Not running / failed to start: a CheckMenuItem row — clicking =
//! start/retry (the row is the toggle). Running: a submenu row (title
//! "✓ <name>", the character checkmark conveys running — muda's
//! CheckMenuItem cannot carry a submenu, hence the row-type change); the
//! submenu holds "open URL / stop / reveal in Finder / copy path". The
//! Engine inside the GUI process remains the single state authority: tray
//! start/stop calls the Engine directly, and the frontend stays in sync
//! via the existing service-event broadcast. The menu is rebuilt whole
//! after any status/set change; copy follows the locale.

use noterm_engine::{ServiceSnapshot, ServiceStatus};
use tauri::menu::{CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Manager};

use crate::AppState;

/// Tray id (the event loop fetches the instance via tray_by_id)
pub const TRAY_ID: &str = "noterm-tray";

/// Menu item id conventions: `toggle.{project_id}` (start/stop toggle) /
/// `openurl.{project_id}` (open URL)
mod item_id {
    pub const SUMMARY: &str = "noop";
    pub const OPEN_APP: &str = "open";
    pub const QUIT: &str = "quit";
    pub const NO_PROJECTS: &str = "noop-empty";
    pub const TOGGLE: &str = "toggle.";
    pub const OPEN_URL: &str = "openurl.";
    pub const REVEAL: &str = "reveal.";
    pub const COPY: &str = "copy.";
}

/// Tray copy (follows the language chosen on the settings page; anything
/// other than zh falls back to English)
pub(crate) struct Labels {
    running: &'static str,
    error: &'static str,
    error_parens: (&'static str, &'static str),
    open: &'static str,
    quit: &'static str,
    open_entry: &'static str,
    stop: &'static str,
    reveal: &'static str,
    copy_path: &'static str,
    no_projects: &'static str,
}

const ZH: Labels = Labels {
    running: "正常运行",
    error: "无法启动",
    error_parens: ("（", "）"),
    open: "打开 NoTerm",
    quit: "退出 NoTerm",
    open_entry: "打开访问入口",
    stop: "停止",
    reveal: "在 Finder 中显示",
    copy_path: "复制路径",
    no_projects: "暂无项目",
};

const EN: Labels = Labels {
    running: "Running",
    error: "Error",
    error_parens: (" (", ")"),
    open: "Open NoTerm",
    quit: "Quit NoTerm",
    open_entry: "Open URL",
    stop: "Stop",
    reveal: "Reveal in Finder",
    copy_path: "Copy Path",
    no_projects: "No projects",
};

pub(crate) fn labels(locale: &str) -> &'static Labels {
    if locale == "zh" { &ZH } else { &EN }
}

/// Row display text for a project: normally just the name (the check
/// state is the status); the error state appends a human-readable suffix —
/// otherwise an unchecked row makes "failed to start" look like "stopped"
pub(crate) fn row_title(l: &Labels, name: &str, status: ServiceStatus) -> String {
    if status == ServiceStatus::Error {
        format!("{name}{}{}{}", l.error_parens.0, l.error, l.error_parens.1)
    } else {
        name.to_string()
    }
}

/// Menu model: plain data, unit-testable without tauri
pub(crate) struct TrayProject {
    pub id: String,
    pub name: String,
    pub status: ServiceStatus,
    /// Only a project that is running and has an access URL can "open"
    /// (the toggle's direction is decided by the live status at click
    /// time)
    pub can_open: bool,
}

pub(crate) struct TrayModel {
    pub running: usize,
    pub total: usize,
    pub projects: Vec<TrayProject>,
}

impl TrayModel {
    /// First-row summary text (also the tray tooltip): "NoTerm · 2/5
    /// running"
    pub fn summary(&self, l: &Labels) -> String {
        if self.total == 0 {
            "NoTerm".to_string()
        } else {
            format!("NoTerm · {}/{} {}", self.running, self.total, l.running)
        }
    }
}

pub(crate) fn build_model(snapshots: &[ServiceSnapshot]) -> TrayModel {
    // Summary count and check state share one definition: starting counts
    // as running (same semantics as the gallery runningCount), otherwise a
    // starting project would be "checked but not counted" — momentarily
    // inconsistent
    let running = snapshots
        .iter()
        .filter(|s| {
            matches!(
                s.state.status,
                ServiceStatus::Running | ServiceStatus::Starting
            )
        })
        .count();
    let mut projects: Vec<TrayProject> = snapshots
        .iter()
        .map(|s| TrayProject {
            id: s.config.id.clone(),
            name: s.config.name.clone(),
            status: s.state.status,
            // Opening the URL of a stopped service would most likely fail;
            // openable only while running
            can_open: s.state.status == ServiceStatus::Running && s.config.url.is_some(),
        })
        .collect();
    // Running ones first (a glance finds the live ones); within a group,
    // sort by name for stability
    projects.sort_by(|a, b| {
        let a_run = matches!(a.status, ServiceStatus::Running | ServiceStatus::Starting);
        let b_run = matches!(b.status, ServiceStatus::Running | ServiceStatus::Starting);
        b_run
            .cmp(&a_run)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    TrayModel {
        running,
        total: snapshots.len(),
        projects,
    }
}

/// Rebuild the tray menu and tooltip whole from the current engine
/// snapshot. Silently skipped when state is not yet managed (very early
/// in setup); a later event triggers the rebuild.
pub(crate) fn rebuild(app: &AppHandle) -> tauri::Result<()> {
    let Some(state) = app.try_state::<std::sync::Mutex<AppState>>() else {
        return Ok(());
    };
    let (snapshots, locale) = {
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        (s.engine.list(), s.locale.clone())
    };

    let model = build_model(&snapshots);
    let l = labels(&locale);

    let summary = MenuItemBuilder::with_id(item_id::SUMMARY, model.summary(l))
        .enabled(false)
        .build(app)?;
    let open_item = MenuItemBuilder::with_id(item_id::OPEN_APP, l.open).build(app)?;
    let quit_item = MenuItemBuilder::with_id(item_id::QUIT, l.quit).build(app)?;

    let mut menu = MenuBuilder::new(app);
    menu = menu.item(&summary).separator().item(&open_item).separator();

    for p in &model.projects {
        let running = matches!(p.status, ServiceStatus::Running | ServiceStatus::Starting);
        if running {
            // Running: submenu row (the ✓ character conveys running).
            // muda's CheckMenuItem cannot carry a submenu, so the row type
            // must switch to Submenu — clicking the row expands the action
            // group
            let row = SubmenuBuilder::new(app, format!("✓ {}", p.name))
                .item(
                    &MenuItemBuilder::with_id(
                        format!("{}{}", item_id::OPEN_URL, p.id),
                        l.open_entry,
                    )
                    .enabled(p.can_open)
                    .build(app)?,
                )
                .separator()
                .item(
                    &MenuItemBuilder::with_id(format!("{}{}", item_id::TOGGLE, p.id), l.stop)
                        .build(app)?,
                )
                .separator()
                .item(
                    &MenuItemBuilder::with_id(format!("{}{}", item_id::REVEAL, p.id), l.reveal)
                        .build(app)?,
                )
                .item(
                    &MenuItemBuilder::with_id(format!("{}{}", item_id::COPY, p.id), l.copy_path)
                        .build(app)?,
                )
                .build()?;
            menu = menu.item(&row);
        } else {
            // Not running / failed: the check row is the toggle —
            // click = start/retry; unchecked = not running
            let item = CheckMenuItemBuilder::with_id(
                format!("{}{}", item_id::TOGGLE, p.id),
                row_title(l, &p.name, p.status),
            )
            .checked(false)
            .build(app)?;
            menu = menu.item(&item);
        }
    }
    if model.projects.is_empty() {
        let empty = MenuItemBuilder::with_id(item_id::NO_PROJECTS, l.no_projects)
            .enabled(false)
            .build(app)?;
        menu = menu.item(&empty);
    }

    let menu = menu.separator().item(&quit_item).build()?;

    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        tray.set_menu(Some(menu))?;
        tray.set_tooltip(Some(model.summary(l)))?;
    }
    Ok(())
}

/// Tray menu click dispatch: toggles go through the Engine (event
/// broadcasts sync the frontend automatically), opens go to the system
/// browser
pub(crate) fn handle_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    // Take ownership: the id must live long enough for a 'static async
    // task
    let id = event.id().as_ref().to_string();
    match id.as_str() {
        item_id::OPEN_APP => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
        item_id::QUIT => app.exit(0),
        _ => {
            let engine = {
                let Some(state) = app.try_state::<std::sync::Mutex<AppState>>() else {
                    return;
                };
                state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .engine
                    .clone()
            };
            if let Some(project_id) = id.strip_prefix(item_id::TOGGLE) {
                let project_id = project_id.to_string();
                // Toggle direction is decided by the live status at click
                // time; stopping a starting service waits on the op lock
                // and lands after the spawn completes, so a service stuck
                // in "starting" can still be stopped
                tauri::async_runtime::spawn(async move {
                    let running = engine
                        .state_of(&project_id)
                        .map(|s| {
                            matches!(s.status, ServiceStatus::Running | ServiceStatus::Starting)
                        })
                        .unwrap_or(false);
                    let _ = if running {
                        engine.stop(&project_id, noterm_engine::Actor::Gui).await
                    } else {
                        engine.start(&project_id, noterm_engine::Actor::Gui).await
                    };
                });
            } else if let Some(project_id) = id.strip_prefix(item_id::REVEAL) {
                let project_id = project_id.to_string();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let path = engine
                        .list()
                        .into_iter()
                        .find(|s| s.config.id == project_id)
                        .map(|s| s.config.path);
                    if let Some(path) = path {
                        use tauri_plugin_opener::OpenerExt;
                        let _ = app.opener().reveal_item_in_dir(path);
                    }
                });
            } else if let Some(project_id) = id.strip_prefix(item_id::COPY) {
                let project_id = project_id.to_string();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let path = engine
                        .list()
                        .into_iter()
                        .find(|s| s.config.id == project_id)
                        .map(|s| s.config.path);
                    if let Some(path) = path {
                        use tauri_plugin_clipboard_manager::ClipboardExt;
                        let _ = app.clipboard().write_text(path);
                    }
                });
            } else if let Some(project_id) = id.strip_prefix(item_id::OPEN_URL) {
                let project_id = project_id.to_string();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let url = engine
                        .list()
                        .into_iter()
                        .find(|s| s.config.id == project_id)
                        .filter(|s| s.state.status == ServiceStatus::Running)
                        .and_then(|s| s.config.url);
                    if let Some(url) = url {
                        use tauri_plugin_opener::OpenerExt;
                        let _ = app.opener().open_url(url, None::<&str>);
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use noterm_engine::{ProjectConfig, ServiceState};

    fn snapshot(
        id: &str,
        name: &str,
        status: ServiceStatus,
        url: Option<String>,
    ) -> ServiceSnapshot {
        ServiceSnapshot {
            config: ProjectConfig {
                id: id.into(),
                name: name.into(),
                note: None,
                path: "/tmp".into(),
                command: "true".into(),
                env: Default::default(),
                url,
                url_auto: false,
                no_ui: false,
                restart: noterm_engine::RestartPolicy::Never,
                tags: Vec::new(),
                stacks: Vec::new(),
            },
            state: ServiceState {
                status,
                ..ServiceState::initial()
            },
        }
    }

    #[test]
    fn running_first_then_alphabetical() {
        let model = build_model(&[
            snapshot("a", "web", ServiceStatus::Stopped, None),
            snapshot("b", "API", ServiceStatus::Running, None),
            snapshot("c", "db", ServiceStatus::Stopped, None),
            snapshot("d", "auth", ServiceStatus::Starting, None),
        ]);
        let ids: Vec<&str> = model.projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["b", "d", "c", "a"],
            "running first, then alphabetical within a group"
        );
    }

    #[test]
    fn openable_only_when_running_with_url() {
        let model = build_model(&[
            snapshot(
                "a",
                "web",
                ServiceStatus::Running,
                Some("http://127.0.0.1:3000".into()),
            ),
            snapshot("b", "api", ServiceStatus::Starting, None),
            snapshot("c", "db", ServiceStatus::Stopped, None),
            snapshot(
                "d",
                "ml",
                ServiceStatus::Error,
                Some("http://127.0.0.1:8000".into()),
            ),
        ]);
        let by_id = |id: &str| model.projects.iter().find(|p| p.id == id).unwrap();

        assert!(by_id("a").can_open, "running with a url: openable");
        assert!(!by_id("b").can_open, "no url: not openable");
        assert!(!by_id("c").can_open, "stopped: not openable");
        assert!(
            !by_id("d").can_open,
            "not running: not openable (even with a url configured)"
        );
    }

    #[test]
    fn summary_text_counts_running() {
        let l = labels("zh");
        let empty = build_model(&[]);
        assert_eq!(empty.summary(l), "NoTerm");

        let model = build_model(&[
            snapshot("a", "web", ServiceStatus::Running, None),
            snapshot("b", "db", ServiceStatus::Stopped, None),
        ]);
        assert_eq!(model.summary(l), "NoTerm · 1/2 正常运行");
        assert_eq!(model.summary(labels("en")), "NoTerm · 1/2 Running");
    }

    #[test]
    fn error_rows_carry_human_suffix_others_stay_clean() {
        let l = labels("zh");
        assert_eq!(row_title(l, "web", ServiceStatus::Error), "web（无法启动）");
        assert_eq!(row_title(l, "web", ServiceStatus::Running), "web");
        assert_eq!(
            row_title(labels("en"), "web", ServiceStatus::Error),
            "web (Error)"
        );
    }

    #[test]
    fn unknown_locale_falls_back_to_english() {
        // Consts get inlined; compare field contents, not addresses
        assert_eq!(labels("fr").quit, EN.quit);
        assert_eq!(labels("en").quit, EN.quit);
        assert_eq!(labels("zh").quit, ZH.quit);
        assert_ne!(labels("zh").quit, EN.quit);
    }
}
