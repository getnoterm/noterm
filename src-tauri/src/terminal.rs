//! Terminal integration: "open in terminal" (directory semantics) plus
//! default-terminal detection and persistence.
//!
//! Why this lives in the shell layer (permission red line): the action is
//! GUI-only — engine / HTTP / MCP cannot reach it; `open -a` is a one-shot
//! LaunchServices-delegated spawn with no lifecycle to manage, so it does
//! not belong in the engine. Detection is a pure fs scan with
//! parameterized base dirs for unit testing.
//!
//! Candidates are .app bundles only: `open -a` locates apps by name, so
//! bundle-less terminals installed via cargo/brew (a common install shape
//! for alacritty/kitty) would only be dead options in the list.
//! Terminal.app ships with the system, is always listed and is the
//! factory default.

use std::path::{Path, PathBuf};

/// Candidate list: (bundle file name, display name). The first entry,
/// Terminal, is the system fallback and is always listed.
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

/// Detection base dirs: /Applications, /System/Applications/Utilities,
/// ~/Applications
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

/// A detected terminal (an option in the settings page dropdown)
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TerminalApp {
    /// App name used by `open -a` (bundle file name without .app; also
    /// the persisted value)
    pub id: String,
    /// Display name (shown in the dropdown)
    pub name: String,
}

/// Detect installed terminals: Terminal is always listed, the rest by
/// .app directory presence, order = candidate order. Pure function (base
/// dirs fully parameterized so unit tests are independent of this
/// machine's real installs)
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

/// Production entry point: the fixed three base dirs (/Applications,
/// system Utilities, ~/Applications)
pub fn detect(home: Option<&Path>) -> Vec<TerminalApp> {
    detect_in(&scan_dirs(home))
}

/// Whether the id is in the candidate whitelist. Persisted and incoming
/// terminal ids must pass this gate — it prevents an archive from being
/// edited into a flag-injection shape (`open -a -evil`); a whitelist is
/// more honest than character rules
pub fn is_known(id: &str) -> bool {
    CANDIDATES
        .iter()
        .any(|(f, _)| f.trim_end_matches(".app") == id)
}

/// Normalize the default terminal: unknown values (corrupted archive /
/// uninstalled terminal) fall back to Terminal
pub fn normalize(id: &str) -> String {
    if is_known(id) {
        id.to_string()
    } else {
        "Terminal".to_string()
    }
}

/// Open a new window in the given terminal at `dir` (directory
/// semantics: project → working dir, tool → the binary's directory).
/// Errors use CmdError codes (localized by the frontend)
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

    /// Detection: candidates hit by directory presence; Terminal always
    /// listed and first
    #[test]
    fn detect_lists_installed_only_with_terminal_first() {
        let dir = std::env::temp_dir().join(format!("nt-term-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home_apps = dir.join("Applications");
        std::fs::create_dir_all(home_apps.join("Warp.app")).unwrap();
        std::fs::create_dir_all(home_apps.join("Ghostty.app")).unwrap();

        let found = detect_in(&[home_apps]);
        let ids: Vec<&str> = found.iter().map(|t| t.id.as_str()).collect();
        // Feed only fixture dirs: assertions are unaffected by what is
        // really installed in /Applications on this machine
        // (id = bundle file name stem, original casing kept)
        assert!(
            ids.starts_with(&["Terminal"]),
            "Terminal is always listed and first"
        );
        assert!(
            ids.contains(&"Warp"),
            "candidates under ~/Applications are detected"
        );
        assert!(ids.contains(&"Ghostty"));
        assert!(
            !ids.contains(&"iTerm"),
            "uninstalled candidates do not appear"
        );

        // Display names follow the candidate table (the iTerm.app →
        // iTerm2 mapping must not drift)
        assert_eq!(
            CANDIDATES
                .iter()
                .find(|(f, _)| *f == "iTerm.app")
                .map(|(_, d)| *d),
            Some("iTerm2")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whitelist and normalization: unknown/injection shapes fall back to
    /// Terminal
    #[test]
    fn unknown_ids_fall_back_to_terminal() {
        assert_eq!(
            normalize("iTerm"),
            "iTerm",
            "known ids pass through unchanged"
        );
        assert_eq!(
            normalize("-evil"),
            "Terminal",
            "flag-shaped ids are rejected"
        );
        assert_eq!(normalize(""), "Terminal");
        assert_eq!(normalize("nonexistent"), "Terminal");
        assert_eq!(
            normalize("terminal"),
            "Terminal",
            "case-sensitive: only an exact stem match counts as known"
        );
        assert!(is_known("Terminal"));
        assert!(!is_known("-evil"));
    }

    /// open_in input validation: unknown terminal / missing directory must
    /// be rejected before spawn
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
