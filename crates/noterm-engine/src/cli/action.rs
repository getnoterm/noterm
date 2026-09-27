//! CLI 工具动作（二期）：更新 / 卸载的命令构造与执行。
//!
//! 铁律（产品设计文档 §八）：动作**只有 GUI 入口**——无 MCP、无 HTTP 写端点，
//! 防提示注入后 Agent 静默改系统。命令构造是纯函数（本文件），执行走
//! engine 的 tokio::process（注入用户真实 PATH，与 launch_session 同链路）。
//!
//! 只覆盖有明确包语义的来源（brew/npm/cargo）；pipx/go/standalone 没有
//! 统一升级通道（pipx 升级要走各自 venv、go install 要重跑命令）——返回
//! None，UI 不显示动作按钮，诚实说"不支持"而不是猜一条命令。
//! （jconsole 事故的教训仍然有效：绝不对陌生二进制跑任意命令。）

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;

use serde::{Deserialize, Serialize};

use super::CliSource;

/// 支持的动作
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliAction {
    Update,
    Uninstall,
}

impl CliAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Uninstall => "uninstall",
        }
    }
}

/// 待执行的包管理器命令（纯数据，不执行）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionCommand {
    pub program: String,
    pub args: Vec<String>,
}

/// 按来源构造动作命令；None = 该来源不支持此动作。
/// `cask`：brew cask（Caskroom 认定）——升级/卸载须带 `--cask`，否则 brew
/// 会按 formula 名去查（查不到或误伤同名公式）。
pub fn action_command(
    source: CliSource,
    package: &str,
    action: CliAction,
    cask: bool,
) -> Option<ActionCommand> {
    let pkg = package.trim();
    if pkg.is_empty() {
        return None;
    }
    if pkg.starts_with('-') {
        // flag 注入形状直接拒绝而非补 `--` 分隔：包名来自磁盘路径解析
        //（Cellar/Caskroom/.pnpm 段），`-` 开头只可能是恶意构造；而各包
        // 管理器对 `--` 的支持不一致（brew 自研解析器、cargo 各子命令
        // 行为有差），为防御把正常名搞坏得不偿失。合法包名（formula/
        // crate/npm 包）无一以 `-` 开头，拒绝无副作用。
        return None;
    }
    if source == CliSource::Homebrew && cask {
        return match action {
            CliAction::Update => Some(ActionCommand {
                program: "brew".into(),
                args: vec!["upgrade".into(), "--cask".into(), pkg.into()],
            }),
            CliAction::Uninstall => Some(ActionCommand {
                program: "brew".into(),
                args: vec!["uninstall".into(), "--cask".into(), pkg.into()],
            }),
        };
    }
    match (source, action) {
        (CliSource::Homebrew, CliAction::Update) => Some(ActionCommand {
            program: "brew".into(),
            args: vec!["upgrade".into(), pkg.into()],
        }),
        (CliSource::Homebrew, CliAction::Uninstall) => Some(ActionCommand {
            program: "brew".into(),
            args: vec!["uninstall".into(), pkg.into()],
        }),
        (CliSource::Npm, CliAction::Update) => Some(ActionCommand {
            program: "npm".into(),
            args: vec!["install".into(), "-g".into(), format!("{pkg}@latest")],
        }),
        (CliSource::Npm, CliAction::Uninstall) => Some(ActionCommand {
            program: "npm".into(),
            args: vec!["uninstall".into(), "-g".into(), pkg.into()],
        }),
        (CliSource::Pnpm, CliAction::Update) => Some(ActionCommand {
            program: "pnpm".into(),
            args: vec!["add".into(), "-g".into(), format!("{pkg}@latest")],
        }),
        (CliSource::Pnpm, CliAction::Uninstall) => Some(ActionCommand {
            program: "pnpm".into(),
            args: vec!["remove".into(), "-g".into(), pkg.into()],
        }),
        (CliSource::Bun, CliAction::Update) => Some(ActionCommand {
            program: "bun".into(),
            args: vec!["add".into(), "-g".into(), format!("{pkg}@latest")],
        }),
        (CliSource::Bun, CliAction::Uninstall) => Some(ActionCommand {
            program: "bun".into(),
            args: vec!["remove".into(), "-g".into(), pkg.into()],
        }),
        (CliSource::Cargo, CliAction::Update) => Some(ActionCommand {
            program: "cargo".into(),
            // 不加 --locked：升级场景恰恰要更新锁外依赖
            args: vec!["install".into(), pkg.into()],
        }),
        (CliSource::Cargo, CliAction::Uninstall) => Some(ActionCommand {
            program: "cargo".into(),
            args: vec!["uninstall".into(), pkg.into()],
        }),
        _ => None,
    }
}

/// 进行中的动作登记（UI 的局部 spinner 与禁用态依据；键 = 工具身份键）
#[derive(Default)]
pub struct ActiveActions {
    inner: StdMutex<HashMap<String, CliAction>>,
}

impl ActiveActions {
    pub fn contains(&self, key: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(key)
    }

    pub fn snapshot(&self) -> HashMap<String, CliAction> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// CAS 语义的登记：已在执行则返回 false（防双击重复触发同一动作）
    pub fn insert_if_absent(&self, key: &str, action: CliAction) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(key.into(), action).is_none()
    }

    pub fn remove(&self, key: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_matrix_per_source() {
        let brew_up = action_command(CliSource::Homebrew, "gh", CliAction::Update, false).unwrap();
        assert_eq!(brew_up.program, "brew");
        assert_eq!(brew_up.args, vec!["upgrade", "gh"]);
        let npm_up = action_command(
            CliSource::Npm,
            "@scope/claude-code",
            CliAction::Update,
            false,
        )
        .unwrap();
        assert_eq!(
            npm_up.args,
            vec!["install", "-g", "@scope/claude-code@latest"]
        );
        let cargo_rm =
            action_command(CliSource::Cargo, "ripgrep", CliAction::Uninstall, false).unwrap();
        assert_eq!(cargo_rm.args, vec!["uninstall", "ripgrep"]);
        let brew_rm =
            action_command(CliSource::Homebrew, "ffmpeg", CliAction::Uninstall, false).unwrap();
        assert_eq!(brew_rm.args, vec!["uninstall", "ffmpeg"]);
    }

    #[test]
    fn unsupported_sources_return_none() {
        for source in [
            CliSource::Pipx,
            CliSource::Go,
            CliSource::Npx,
            CliSource::Standalone,
            CliSource::Unknown,
        ] {
            for action in [CliAction::Update, CliAction::Uninstall] {
                assert!(
                    action_command(source, "whatever", action, false).is_none(),
                    "{source:?} 不该有命令"
                );
            }
        }
        // 空包名同样拒绝
        assert!(action_command(CliSource::Homebrew, "  ", CliAction::Update, false).is_none());
    }

    /// cask 与 formula 同为 Homebrew 来源，命令矩阵必须分流
    ///（--cask 缺失会按 formula 名误查/误卸）
    #[test]
    fn cask_commands_carry_the_flag() {
        let up = action_command(CliSource::Homebrew, "flutter", CliAction::Update, true).unwrap();
        assert_eq!(up.args, vec!["upgrade", "--cask", "flutter"]);
        let rm =
            action_command(CliSource::Homebrew, "flutter", CliAction::Uninstall, true).unwrap();
        assert_eq!(rm.args, vec!["uninstall", "--cask", "flutter"]);
    }

    /// npm 系三通道（npm/pnpm/bun）命令各自正确——归因准头直接决定升级
    /// 落到哪个包管理器（npm -g 装不进 pnpm 的目录，会留下双份旧版）
    #[test]
    fn npm_family_commands_route_to_their_manager() {
        let pnpm_up =
            action_command(CliSource::Pnpm, "prettier", CliAction::Update, false).unwrap();
        assert_eq!(pnpm_up.program, "pnpm");
        assert_eq!(pnpm_up.args, vec!["add", "-g", "prettier@latest"]);
        let bun_up = action_command(CliSource::Bun, "prettier", CliAction::Update, false).unwrap();
        assert_eq!(bun_up.program, "bun");
        assert_eq!(bun_up.args, vec!["add", "-g", "prettier@latest"]);
        let pnpm_rm =
            action_command(CliSource::Pnpm, "prettier", CliAction::Uninstall, false).unwrap();
        assert_eq!(pnpm_rm.args, vec!["remove", "-g", "prettier"]);
        let bun_rm =
            action_command(CliSource::Bun, "prettier", CliAction::Uninstall, false).unwrap();
        assert_eq!(bun_rm.args, vec!["remove", "-g", "prettier"]);
    }

    /// flag 注入形状：`-` 开头的包名（磁盘路径解析出的畸形段）一律拒绝，
    /// 不构造任何命令——合法包名无一以 `-` 开头
    #[test]
    fn leading_dash_package_is_rejected() {
        for source in [
            CliSource::Homebrew,
            CliSource::Npm,
            CliSource::Pnpm,
            CliSource::Bun,
            CliSource::Cargo,
        ] {
            for action in [CliAction::Update, CliAction::Uninstall] {
                assert!(
                    action_command(source, "-evil", action, false).is_none(),
                    "{source:?} 不该接受 - 开头包名"
                );
            }
        }
        // cask 分支同样把守
        assert!(action_command(CliSource::Homebrew, "-evil", CliAction::Uninstall, true).is_none());
    }

    #[test]
    fn active_actions_tracks_keys() {
        let a = ActiveActions::default();
        assert!(a.insert_if_absent("k", CliAction::Update));
        assert!(!a.insert_if_absent("k", CliAction::Update), "重复登记被拒");
        assert!(a.contains("k"));
        assert_eq!(a.snapshot().len(), 1);
        a.remove("k");
        assert!(a.insert_if_absent("k", CliAction::Update), "移除后可再登记");
    }
}
