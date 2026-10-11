//! 托盘（macOS 菜单栏）常驻：一行一项目，状态与动作就近。
//!
//! 未运行/无法启动：CheckMenuItem 勾选行——点击 = 启动/重试（行即开关）。
//! 运行中：子菜单行（标题 "✓ 项目名"，字符勾选表达在跑——muda 的
//! CheckMenuItem 不支持挂子菜单，只能换行型），子菜单收纳
//! 「打开访问入口 / 停止 / 在 Finder 中显示 / 复制路径」。
//! 状态权威源仍是 GUI 进程内的 Engine：托盘启停直接调 Engine，前端经既有
//! service-event 广播同步。菜单在任何状态/集合变化后整体重建，文案跟随 locale。

use noterm_engine::{ServiceSnapshot, ServiceStatus};
use tauri::menu::{CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Manager};

use crate::AppState;

/// 托盘 id（事件循环里经 tray_by_id 取回实例）
pub const TRAY_ID: &str = "noterm-tray";

/// 菜单条目 id 约定：`toggle.{project_id}`（启停开关）/ `openurl.{project_id}`（打开入口）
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

/// 托盘文案（跟随前端设置页选择的语言；en 之外一律回退中文）
pub(crate) struct Labels {
    running: &'static str,
    error: &'static str,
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
    open: "Open NoTerm",
    quit: "Quit NoTerm",
    open_entry: "Open URL",
    stop: "Stop",
    reveal: "Reveal in Finder",
    copy_path: "Copy Path",
    no_projects: "No projects",
};

pub(crate) fn labels(locale: &str) -> &'static Labels {
    if locale == "en" { &EN } else { &ZH }
}

/// 项目行的展示文案：常态只留名字（勾选态即状态）；错误态追加人话后缀，
/// 否则勾选未中会让"起不来"看起来像"被停了"
pub(crate) fn row_title(l: &Labels, name: &str, status: ServiceStatus) -> String {
    if status == ServiceStatus::Error {
        format!("{name}（{}）", l.error)
    } else {
        name.to_string()
    }
}

/// 菜单模型：纯数据，可脱离 tauri 单测
pub(crate) struct TrayProject {
    pub id: String,
    pub name: String,
    pub status: ServiceStatus,
    /// 仅运行中且有访问入口的项目可"打开"（启停开关方向由点击时实时状态决定）
    pub can_open: bool,
}

pub(crate) struct TrayModel {
    pub running: usize,
    pub total: usize,
    pub projects: Vec<TrayProject>,
}

impl TrayModel {
    /// 首行摘要文案（也是托盘 tooltip）："NoTerm · 2/5 正常运行"
    pub fn summary(&self, l: &Labels) -> String {
        if self.total == 0 {
            "NoTerm".to_string()
        } else {
            format!("NoTerm · {}/{} {}", self.running, self.total, l.running)
        }
    }
}

pub(crate) fn build_model(snapshots: &[ServiceSnapshot]) -> TrayModel {
    // 摘要计数与勾选态同口径：启动中也在跑（画廊 runningCount 同款语义），
    // 否则启动中的项目"勾了但计数没算"，瞬间不一致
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
            // 已停止的服务点 URL 大概率失败，只在运行时可打开
            can_open: s.state.status == ServiceStatus::Running && s.config.url.is_some(),
        })
        .collect();
    // 在跑的排前面（扫一眼先看到活的），组内按名字排序保持稳定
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

/// 依据当前引擎快照整体重建托盘菜单与 tooltip。
/// state 未挂载（setup 极早期）时静默跳过，由后续事件触发重建。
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
            // 运行中：子菜单行（✓ 字符勾选表达在跑）。muda 的 CheckMenuItem
            // 不支持挂子菜单，行型必须换成 Submenu——行点击展开动作组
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
            // 未运行/无法启动：勾选行即开关——点击 = 启动/重试；勾选空即未跑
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

/// 托盘菜单点击分发：开关行走 Engine（事件广播自动同步前端），打开行走系统浏览器
pub(crate) fn handle_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    // owned 化：id 需要跨入 'static 的异步任务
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
                // 开关语义按点击时的实时状态决定方向；starting 的停止会等 op 锁
                // 到 spawn 完成后落地，卡死在"正在启动"同样能停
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
            "在跑的排前面，组内按名字排序"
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

        assert!(by_id("a").can_open, "运行中且有 url：可打开");
        assert!(!by_id("b").can_open, "无 url 不可打开");
        assert!(!by_id("c").can_open, "已停止不可打开");
        assert!(!by_id("d").can_open, "非运行中不可打开（即便配了 url）");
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
            "web（Error）"
        );
    }

    #[test]
    fn unknown_locale_falls_back_to_chinese() {
        // const 会被内联，比较字段内容而非地址
        assert_eq!(labels("fr").quit, ZH.quit);
        assert_eq!(labels("en").quit, EN.quit);
        assert_ne!(labels("zh").quit, EN.quit);
    }
}
