//! 终端集成：「使用终端打开」（目录语义，2026-09-27 定案）+ 默认终端检测
//! 与持久化。
//!
//! 放壳层的理由（权限红线）：动作只有 GUI 入口——engine / HTTP / MCP 均无法
//! 触达；`open -a` 是一次性委托 LaunchServices 的 spawn，没有需要管理的
//! 生命周期，不进引擎。检测是纯 fs 扫描，基目录参数化以便单测。
//!
//! 候选只认 .app bundle：`open -a` 按 app 名定位，cargo/brew 装的无 bundle
//! 终端（alacritty/kitty 的常见安装形态）列出来只会是哑选项。Terminal.app
//! 系统必装，永远在列且为出厂默认（owner 裁定 2026-09-27）。

use std::path::{Path, PathBuf};

/// 候选清单：(bundle 文件名, 展示名)。首项 Terminal 为系统兜底，恒在列。
const CANDIDATES: &[(&str, &str)] = &[
    ("Terminal.app", "Terminal"),
    ("iTerm.app", "iTerm2"),
    ("Warp.app", "Warp"),
    ("Ghostty.app", "Ghostty"),
    ("WezTerm.app", "WezTerm"),
    ("Alacritty.app", "Alacritty"),
    ("Kitty.app", "Kitty"),
    ("Hyper.app", "Hyper"),
];

/// 检测基目录：/Applications、/System/Applications/Utilities、~/Applications
fn scan_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Some(h) = home {
        dirs.push(h.join("Applications"));
    }
    dirs
}

/// 一个检测到的终端（设置页下拉的选项）
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TerminalApp {
    /// `open -a` 用的应用名（bundle 文件名去 .app；也是持久化存档值）
    pub id: String,
    /// 展示名（下拉里显示）
    pub name: String,
}

/// 检测已安装终端：Terminal 永远在列，其余按 .app 目录存在性，序 = 候选序。
/// 纯函数（基目录全参数化，单测不受本机真实安装影响）
fn detect_in(dirs: &[PathBuf]) -> Vec<TerminalApp> {
    CANDIDATES
        .iter()
        .filter(|(file, _)| *file == "Terminal.app" || dirs.iter().any(|d| d.join(file).is_dir()))
        .map(|(file, display)| TerminalApp {
            id: file.trim_end_matches(".app").to_string(),
            name: display.to_string(),
        })
        .collect()
}

/// 生产入口：固定三基目录（/Applications、系统 Utilities、~/Applications）
pub fn detect(home: Option<&Path>) -> Vec<TerminalApp> {
    detect_in(&scan_dirs(home))
}

/// id 是否在候选白名单。存档/入参的终端 id 都要先过这一关——防存档被改成
/// flag 注入形状（`open -a -evil`），白名单比字符规则诚实
pub fn is_known(id: &str) -> bool {
    CANDIDATES
        .iter()
        .any(|(f, _)| f.trim_end_matches(".app") == id)
}

/// 归一化默认终端：未知值（存档损坏/该终端已卸载）回落 Terminal
pub fn normalize(id: &str) -> String {
    if is_known(id) {
        id.to_string()
    } else {
        "Terminal".to_string()
    }
}

/// 在指定终端中新开窗口并定位到 `dir`（目录语义：项目 → 工作目录，
/// 工具 → 二进制所在目录）。错误走 CmdError 码（前端本地化）
pub async fn open_in(app_id: &str, dir: &Path) -> Result<(), crate::CmdError> {
    if !is_known(app_id) {
        return Err(crate::CmdError::coded_detail("unknown_terminal", app_id));
    }
    if !dir.is_dir() {
        return Err(crate::CmdError::coded_detail(
            "dir_not_found",
            dir.display().to_string(),
        ));
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::process::Command::new("open")
            .arg("-a")
            .arg(app_id)
            .arg(dir)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| crate::CmdError::coded("open_terminal_timeout"))?
    .map_err(|e| crate::CmdError::coded_detail("open_terminal_failed", e.to_string()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(crate::CmdError::coded_detail(
            "open_terminal_failed",
            format!("open exit code {}", out.status.code().unwrap_or(-1)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 检测：候选按目录存在性命中；Terminal 恒在列且排首
    #[test]
    fn detect_lists_installed_only_with_terminal_first() {
        let dir = std::env::temp_dir().join(format!("nt-term-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home_apps = dir.join("Applications");
        std::fs::create_dir_all(home_apps.join("Warp.app")).unwrap();
        std::fs::create_dir_all(home_apps.join("Ghostty.app")).unwrap();

        let found = detect_in(&[home_apps]);
        let ids: Vec<&str> = found.iter().map(|t| t.id.as_str()).collect();
        // 只喂夹具目录：断言不受本机 /Applications 真实安装影响
        //（id = bundle 文件名 stem，保留原大小写）
        assert!(ids.starts_with(&["Terminal"]), "Terminal 恒在列且排首");
        assert!(ids.contains(&"Warp"), "~/Applications 下的候选命中");
        assert!(ids.contains(&"Ghostty"));
        assert!(!ids.contains(&"iTerm"), "未安装的候选不出现");

        // 展示名跟候选表（iTerm.app → iTerm2 的映射不能漂）
        assert_eq!(
            CANDIDATES
                .iter()
                .find(|(f, _)| *f == "iTerm.app")
                .map(|(_, d)| *d),
            Some("iTerm2")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 白名单与归一化：未知/注入形状回落 Terminal
    #[test]
    fn unknown_ids_fall_back_to_terminal() {
        assert_eq!(normalize("iTerm"), "iTerm", "已知 id 原样通过");
        assert_eq!(normalize("-evil"), "Terminal", "flag 形状拒绝");
        assert_eq!(normalize(""), "Terminal");
        assert_eq!(normalize("不存在"), "Terminal");
        assert_eq!(
            normalize("terminal"),
            "Terminal",
            "大小写敏感：只有 stem 精确匹配才算已知"
        );
        assert!(is_known("Terminal"));
        assert!(!is_known("-evil"));
    }

    /// open_in 的入参校验：未知终端 / 目录不存在都要在 spawn 之前拦下
    #[tokio::test]
    async fn open_in_validates_before_spawn() {
        let err = open_in("-evil", Path::new("/tmp")).await.unwrap_err();
        assert_eq!(err.code, "unknown_terminal");
        assert!(
            open_in("Terminal", Path::new("/definitely/not/exist"))
                .await
                .is_err()
        );
    }
}
