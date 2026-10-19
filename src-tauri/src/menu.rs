//! App system menu bar (macOS): App / Edit / View / Window groups.
//! The Edit group and window operations all use predefined menu items
//! (PredefinedMenuItem) — the system takes over text editing and window
//! behavior and the keyboard shortcuts work natively without frontend
//! handling; custom items (settings/sidebar/view mode) are forwarded to
//! the frontend via menu_event for dispatch.

use tauri::Emitter;
use tauri::menu::{AboutMetadataBuilder, MenuBuilder, MenuItemBuilder, SubmenuBuilder};

/// Build and attach the menu bar for the given UI language. Repeatedly
/// callable to rebuild after a language switch.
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

    // App menu (macOS takes the first submenu as the application menu):
    // About / Settings / Quit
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

    // Edit menu: all predefined items — text-editing shortcuts in input
    // fields (⌘C/⌘V…) are handled by the system, and this menu layer is a
    // precondition for those shortcuts to work, not something users "click"
    let edit_submenu = SubmenuBuilder::new(app, m_edit)
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;

    // View menu: give the existing sidebar toggle and view-mode switch
    // menu entries and shortcuts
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

    // Window menu: predefined items handled by the system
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

/// Custom menu item dispatch: Rust menu_event → frontend menu-action
/// event
pub fn on_menu_event(app: &tauri::AppHandle, event: &tauri::menu::MenuEvent) {
    let id = event.id().as_ref();
    match id {
        "open-settings" | "toggle-sidebar" | "view-gallery" | "view-list" => {
            let _ = app.emit("menu-action", id);
        }
        _ => {}
    }
}
