//! CLI 工具动作（二期）：更新 / 卸载的命令构造与执行。
//!
//! 铁律（产品设计文档 §八）：动作**只有 GUI 入口**——无 MCP、无 HTTP 写端点，
//! 防提示注入后 Agent 静默改系统。命令构造是纯函数（本文件），执行走
//! engine 的 tokio::process（注入用户真实 PATH，与 launch_session 同链路）。
//!
//! 只覆盖有明确包语义的来源（brew/npm/cargo）；pipx/go/standalone 没有
//! 统一升级通道（pipx 升级要走各自 venv、go install 要重跑命令）——返回
//! None，UI 不显示动作按钮，诚实说"不支持"而不是猜一条命令。
//! npx 缓存条目例外地只开更新不开卸载：`npx -y pkg@latest` 会解析新版本
//! 落成新的 _npx hash 目录（扫描取最新目录即生效），但删除缓存目录是
//! fs 手术（`npm cache clean` 才是正主），不出卸载命令。
//! （jconsole 事故的教训仍然有效：绝不对陌生二进制跑任意命令。）

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;

use serde::{Deserialize, Serialize};

use super::CliSource;

/// 支持的动作。Remove = 独立工具的删除（废纸篓语义，见 [`trash_command`]）——
/// 不走包管理器，[`action_command`] 对它恒 None。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliAction {
    Update,
    Uninstall,
    Remove,
}

impl CliAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Uninstall => "uninstall",
            Self::Remove => "remove",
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
            // 删除不是包管理器动作（trash_command 通道），矩阵恒不出
            CliAction::Remove => None,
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
        // npx 缓存更新：@latest 解析出新版本并落进新的 _npx hash 目录
        //（旧目录留给 npm cache clean；扫描按最新目录取版本，即"已更新"）。
        // 尾附 --version 让常规 CLI 打印版本即退；不认该 flag 的 stdio
        // server 类也会因 stdin 关闭（run_child_streaming 恒 null）立即
        // EOF 退出——缓存装载在运行之前完成，退出码不影响更新结果
        (CliSource::Npx, CliAction::Update) => Some(ActionCommand {
            program: "npx".into(),
            args: vec!["-y".into(), format!("{pkg}@latest"), "--version".into()],
        }),
        _ => None,
    }
}

/// 独立工具删除（P1 循环 C）的资格判定：仅 Standalone/Unknown 来源且**无包
/// 管理器可退**（无包名——有包名的走包管理器卸载，动作矩阵已有）。其余
/// 来源（brew/npm/pipx/go…）各有归属，不归废纸篓管。
pub fn removable_standalone(tool: &super::CliTool) -> bool {
    matches!(tool.source, CliSource::Standalone | CliSource::Unknown)
        && tool.package.as_deref().is_none_or(|p| p.trim().is_empty())
}

/// 删除命令构造（纯函数）：macOS **废纸篓**语义——`osascript` 请 Finder 把
/// 文件移入 Trash，可在废纸篓中恢复。osascript 是系统二进制（/usr/bin），
/// 无 jconsole 类陌生二进制副作用；命令经 argv 传递（无 shell 拼接）。
/// 路径形状三拒绝：空 / 相对路径（`POSIX file` 会按 cwd 解析，行为未定义）/
/// 含 `"`（AppleScript 字符串字面量终止符——路径里塞 `x" & (do shell
/// script "evil") & "` 可注入任意 AppleScript；合法可执行文件路径不含引号，
/// 拒绝无副作用。含 `\` 的路径只会让 osascript 编译报错，无法越出字符串，
/// 不构成注入面）。
pub fn trash_command(path: &str) -> Option<ActionCommand> {
    let p = path.trim();
    if p.is_empty() || !p.starts_with('/') || p.contains('"') {
        return None;
    }
    Some(ActionCommand {
        program: "osascript".into(),
        args: vec![
            "-e".into(),
            format!("tell application \"Finder\" to delete POSIX file \"{p}\""),
        ],
    })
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
        // Npx 只开更新（缓存刷新），卸载不出命令——见函数头注释
        for source in [
            CliSource::Pipx,
            CliSource::Go,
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
        assert!(action_command(CliSource::Npx, "w", CliAction::Uninstall, false).is_none());
        // 空包名同样拒绝
        assert!(action_command(CliSource::Homebrew, "  ", CliAction::Update, false).is_none());
    }

    /// npx 缓存条目的更新命令：@latest 刷新缓存 + --version 快退（stdio
    /// server 类靠 stdin null 兜底）；卸载恒无命令
    #[test]
    fn npx_update_refreshes_cache_only() {
        let c = action_command(
            CliSource::Npx,
            "chrome-devtools-mcp",
            CliAction::Update,
            false,
        )
        .unwrap();
        assert_eq!(c.program, "npx");
        assert_eq!(
            c.args,
            vec!["-y", "chrome-devtools-mcp@latest", "--version"]
        );
        assert!(action_command(CliSource::Npx, "x", CliAction::Uninstall, false).is_none());
        assert!(action_command(CliSource::Npx, "x", CliAction::Remove, false).is_none());
    }

    /// Remove 是废纸篓通道（trash_command），不经包管理器：任何来源/包名
    /// 组合下 action_command 都不得为它构造命令
    #[test]
    fn remove_never_builds_a_package_manager_command() {
        for source in [
            CliSource::Homebrew,
            CliSource::Npm,
            CliSource::Pnpm,
            CliSource::Bun,
            CliSource::Cargo,
            CliSource::Standalone,
        ] {
            assert!(
                action_command(source, "gh", CliAction::Remove, false).is_none(),
                "{source:?} 的 remove 不该有包管理器命令"
            );
        }
        assert!(action_command(CliSource::Homebrew, "flutter", CliAction::Remove, true).is_none());
    }

    /// 删除资格矩阵：Standalone/Unknown 且无包名才可删；有包名（含 pending
    /// 上报存根形态）与其它来源一律拒绝——它们的卸载归包管理器/自身归属
    #[test]
    fn removable_standalone_matrix() {
        let base = |source: CliSource, package: Option<&str>| super::super::CliTool {
            key: "k".into(),
            name: "t".into(),
            path: "/bin/t".into(),
            source,
            package: package.map(str::to_string),
            bins: None,
            version: None,
            latest: None,
            checked_at_ms: None,
            repository: None,
            install_cmd: None,
            cask: false,
            installed_at_ms: None,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
            login_state: None,
            mcp_servers: None,
            description: None,
            license: None,
            version_history: None,
            used_by: None,
            attribution: super::super::Attribution::unknown(),
        };
        assert!(removable_standalone(&base(CliSource::Standalone, None)));
        assert!(removable_standalone(&base(CliSource::Unknown, None)));
        // 有包管理器可退（有包名）→ 拒绝（包语义工具走卸载矩阵）
        assert!(!removable_standalone(&base(
            CliSource::Standalone,
            Some("x")
        )));
        assert!(!removable_standalone(&base(CliSource::Unknown, Some("x"))));
        // 其它来源各有归属，不归废纸篓管
        for source in [
            CliSource::Homebrew,
            CliSource::Npm,
            CliSource::Pnpm,
            CliSource::Bun,
            CliSource::Cargo,
            CliSource::Pipx,
            CliSource::Go,
            CliSource::Npx,
        ] {
            assert!(
                !removable_standalone(&base(source, None)),
                "{source:?} 不可删"
            );
        }
    }

    /// 废纸篓命令构造：合法绝对路径出 osascript Finder delete；形状三拒绝
    ///（空 / 相对 / 含引号——引号是 AppleScript 注入面，见 trash_command 注释）
    #[test]
    fn trash_command_builds_osascript_and_rejects_bad_shapes() {
        let cmd = trash_command("/Users/x/.local/bin/dws").unwrap();
        assert_eq!(cmd.program, "osascript");
        assert_eq!(
            cmd.args,
            vec![
                "-e".to_string(),
                "tell application \"Finder\" to delete POSIX file \"/Users/x/.local/bin/dws\""
                    .to_string(),
            ]
        );
        // 带空格的路径原样进 AppleScript 字符串（argv 传递，无 shell 拼接）
        assert!(trash_command("/opt/my tools/bin").is_some());
        assert!(trash_command("").is_none(), "空路径拒绝");
        assert!(trash_command("   ").is_none(), "空白路径拒绝");
        assert!(trash_command("relative/path").is_none(), "相对路径拒绝");
        assert!(
            trash_command("/bin/x\" & (do shell script \"evil\") & \"").is_none(),
            "引号注入形状拒绝"
        );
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
