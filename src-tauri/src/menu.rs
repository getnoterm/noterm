//! 应用系统菜单栏（macOS）：App / Edit / View / Window 四组。
//! Edit 组与窗口操作全部使用预定义菜单项（PredefinedMenuItem）——
//! 系统自动接管文本编辑与窗口行为，键盘快捷键原生生效，无需前端处理；
//! 自定义项（设置/侧栏/视图形态）经 menu_event 回传前端分发。

use tauri::Emitter;
use tauri::menu::{AboutMetadataBuilder, MenuBuilder, MenuItemBuilder, SubmenuBuilder};

/// 按界面语言构建并挂载菜单栏。语言切换后可重复调用重建。
pub fn build_and_set(app: &tauri::AppHandle, locale: &str) -> tauri::Result<()> {
    let zh = locale == "zh";
    let (m_edit, m_view, m_window) = if zh {
        ("编辑", "显示", "窗口")
    } else {
        ("Edit", "View", "Window")
    };
    let (settings, toggle_sidebar, gallery, list) = if zh {
        ("设置…", "切换侧栏", "画廊视图", "列表视图")
    } else {
        ("Settings…", "Toggle Sidebar", "Gallery View", "List View")
    };

    // App 菜单（macOS 取第一个子菜单作为应用菜单）：About / 设置 / 退出
    let app_submenu = SubmenuBuilder::new(app, "NoTerm")
        .about(Some(
            AboutMetadataBuilder::new()
                .name(Some("NoTerm"))
                .version(Some(app.package_info().version.to_string()))
                .build(),
        ))
        .separator()
        .item(
            &MenuItemBuilder::with_id("open-settings", settings)
                .accelerator("CmdOrCtrl+,")
                .build(app)?,
        )
        .separator()
        .quit()
        .build()?;

    // Edit 菜单：全部预定义项——输入框的文本编辑快捷键（⌘C/⌘V…）由系统接管，
    // 这层菜单是快捷键生效的必要条件，不是给用户"点"的
    let edit_submenu = SubmenuBuilder::new(app, m_edit)
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;

    // View 菜单：把既有的侧栏开关与视图形态切换挂上菜单入口与快捷键
    let view_submenu = SubmenuBuilder::new(app, m_view)
        .item(
            &MenuItemBuilder::with_id("toggle-sidebar", toggle_sidebar)
                .accelerator("Ctrl+Cmd+S")
                .build(app)?,
        )
        .separator()
        .item(
            &MenuItemBuilder::with_id("view-gallery", gallery)
                .accelerator("CmdOrCtrl+1")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id("view-list", list)
                .accelerator("CmdOrCtrl+2")
                .build(app)?,
        )
        .build()?;

    // Window 菜单：预定义项由系统接管
    let window_submenu = SubmenuBuilder::new(app, m_window)
        .minimize()
        .maximize()
        .separator()
        .bring_all_to_front()
        .build()?;

    let menu = MenuBuilder::new(app)
        .item(&app_submenu)
        .item(&edit_submenu)
        .item(&view_submenu)
        .item(&window_submenu)
        .build()?;

    app.set_menu(menu)?;
    Ok(())
}

/// 菜单自定义项分发：Rust menu_event → 前端 menu-action 事件
pub fn on_menu_event(app: &tauri::AppHandle, event: &tauri::menu::MenuEvent) {
    let id = event.id().as_ref();
    match id {
        "open-settings" | "toggle-sidebar" | "view-gallery" | "view-list" => {
            let _ = app.emit("menu-action", id);
        }
        _ => {}
    }
}
