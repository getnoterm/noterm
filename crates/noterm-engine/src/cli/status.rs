//! 工具状态机：版本人话状态、版本比较与清单排序。
//!
//! 状态判定是引擎单点（GUI/HTTP/MCP 三路消费同一结果，不出现第二份实现）。
//! 优先级（高 → 低）：已忽略 > 有新版本 > 已是最新 > 未检查。
//!
//! 「刚装好/很少使用」两类时间态已于 2026-09-21 移除：时间态与版本态混在
//! 一起互相干扰，且时间依据（Spotlight 最近使用）在多数机器探测不出来、
//! 装不出准确状态——清单只回答版本问题。

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use super::{CliSource, CliTool, CliUserEntry, VersionSource};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliStatus {
    UpdateAvailable,
    UpToDate,
    NotChecked,
    Ignored,
}

impl CliStatus {
    /// 排序优先级（数值小在前）
    pub fn rank(self) -> u8 {
        match self {
            Self::UpdateAvailable => 1,
            Self::UpToDate => 2,
            Self::NotChecked => 3,
            Self::Ignored => 9,
        }
    }
}

/// 生效的版本来源仓库（人工层 repo_url 优先于自动层推断；空串视为未设置）
pub fn effective_repo<'a>(tool: &'a CliTool, user: Option<&'a CliUserEntry>) -> Option<&'a str> {
    user.and_then(|u| u.repo_url.as_deref())
        .or(tool.repository.as_deref())
        .filter(|s| !s.trim().is_empty())
}

/// 人工层 repo_url 单独取出（version_source 的终局覆盖层；空串视为未设置）
pub fn manual_repo(user: Option<&CliUserEntry>) -> Option<&str> {
    user.and_then(|u| u.repo_url.as_deref())
        .filter(|s| !s.trim().is_empty())
}

/// 最新版本的查询源——**安装来源与版本来源解耦的单点**，优先级（高 → 低，
/// 2026-10-13 GitHub 降级裁定）：
/// 1. **人工 repo_url**（终局覆盖：用户显式配置的仓库是明确意图）；
/// 2. **包语义 → 安装通道注册表**（npm 系四来源共用 npm registry；
///    brew formula/cask、cargo 同理——装在哪个通道就跟哪个通道的版本）；
/// 3. **名录 npm 身份**（standalone 安装的 Agent 反查官方 npm 包——发布
///    流水线先过 npm，registry 元数据即权威版本源，匿名可查且不受
///    GitHub API 限流）；
/// 4. **自动层 repository**（名录官方仓库 / curl|sh 归因取证）→ GitRepo
///    兜底（GitHub 限流敏感：只服务 3、4 都不命中的工具，如 go install）；
/// 5. 都没有 → None（"未检查"都是谎话，不出状态）。
///
/// `manual_repo` 只收**人工层**的 repo_url——自动层 repository 在 tool 上、
/// 永远排在注册表之后（旧实现的 repo 优先曾让 npm 安装的 codex/opencode
/// 也被名录仓库带去 GitHub，GitHub 通道因此从边缘变主流，本重排修正）。
pub fn version_source(tool: &CliTool, manual_repo: Option<&str>) -> Option<VersionSource> {
    if let Some((host, repo)) = manual_repo.and_then(super::parse_repo_url) {
        return Some(VersionSource::GitRepo { host, repo });
    }
    // 注册表通道需要包语义（无包名的独立工具没有可查的登记处）
    if tool
        .package
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty())
    {
        return match tool.source {
            CliSource::Homebrew => Some(if tool.cask {
                VersionSource::BrewCaskApi
            } else {
                VersionSource::BrewApi
            }),
            CliSource::Npm | CliSource::Pnpm | CliSource::Bun | CliSource::Npx => {
                Some(VersionSource::NpmRegistry)
            }
            CliSource::Cargo => Some(VersionSource::CratesIo),
            // 带包名但无注册表通道的来源（pipx 等）继续往下找兜底
            _ => None,
        };
    }
    // standalone 的名录 Agent：官方 npm 包身份（发布流水线先过 npm）
    if super::agent::known_npm_package(&tool.name, None).is_some() {
        return Some(VersionSource::NpmRegistry);
    }
    // 自动层仓库兜底（名录回填 / 安装脚本取证）
    if let Some((host, repo)) = tool.repository.as_deref().and_then(super::parse_repo_url) {
        return Some(VersionSource::GitRepo { host, repo });
    }
    None
}

/// 查询 ident（注册表包名 / "owner/repo"）——与 [`version_source`] 同一
/// 单点的伴生解析：GitRepo 用仓库身份；注册表源用 `package`，standalone
/// Agent 无包语义时回填名录 npm 身份（server 据此分组发查询，不再自推）。
pub fn source_ident(tool: &CliTool, target: &VersionSource) -> Option<String> {
    match target {
        VersionSource::GitRepo { repo, .. } => Some(repo.clone()),
        _ => tool
            .package
            .clone()
            .or_else(|| super::agent::known_npm_package(&tool.name, None).map(String::from))
            .filter(|p| !p.trim().is_empty()),
    }
}

/// 是否有更新源可查（注册表或 git 仓库）。独立/pipx/go/未知来源默认没有，
/// 但配置仓库地址或命中名录 npm 身份后即有——版本追踪与安装来源解耦。
pub fn checkable(tool: &CliTool, manual_repo: Option<&str>) -> bool {
    version_source(tool, manual_repo).is_some()
}

/// 合并人工层后的状态判定；None = 该工具没有可陈述的状态（无更新源且
/// 未配置自定义检查，或本地版本未知无法比对）。ignored 人工标记压过一切。
pub fn compute(tool: &CliTool, user: Option<&CliUserEntry>) -> Option<CliStatus> {
    if user.is_some_and(|u| u.ignored) {
        return Some(CliStatus::Ignored);
    }
    if let (Some(v), Some(l)) = (&tool.version, &tool.latest)
        && compare_version(v, l) == Ordering::Less
    {
        return Some(CliStatus::UpdateAvailable);
    }
    match (&tool.version, &tool.latest) {
        // 比对过且一致 → 已是最新
        (Some(_), Some(_)) => Some(CliStatus::UpToDate),
        // 只有最新版（自定义检查查到、本地版本未知）→ 无法比对，不出状态
        (None, Some(_)) => None,
        // 有更新源但没查过 → 未检查；无更新源 → 无状态
        (_, None) if checkable(tool, manual_repo(user)) => Some(CliStatus::NotChecked),
        (_, None) => None,
    }
}

/// 宽松版本比较：按 `.` 分段，段内"前导数字"数值比较、余下字典比较；
/// 前缀相同段少者为小；`-` 后缀视为 pre-release，小于无后缀。
/// 不追求 semver 全语义——包管理器世界的版本（2.101.0 / 0.153.4 / 1.2-beta.3）够用。
pub fn compare_version(a: &str, b: &str) -> Ordering {
    let (a_main, a_pre) = split_pre(a);
    let (b_main, b_pre) = split_pre(b);
    let ord = compare_segments(a_main, b_main);
    if ord != Ordering::Equal {
        return ord;
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(x), Some(y)) => compare_segments(x, y),
    }
}

fn split_pre(v: &str) -> (&str, Option<&str>) {
    match v.split_once('-') {
        Some((main, pre)) => (main, Some(pre)),
        None => (v, None),
    }
}

fn compare_segments(a: &str, b: &str) -> Ordering {
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = compare_segment(x, y);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn compare_segment(x: &str, y: &str) -> Ordering {
    let nx = leading_number(x);
    let ny = leading_number(y);
    match (nx, ny) {
        (Some(a), Some(b)) if a != b => a.cmp(&b),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        _ => x.cmp(y),
    }
}

/// 段的前导数字（"101" → 101；"2a" → 2；"beta" → None）
fn leading_number(s: &str) -> Option<u64> {
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

/// 快照排序：置顶 > 状态优先级（无状态沉底）> 新装在前（安装时间倒序）> 名称字典序
pub fn sort_entries(entries: &mut [super::CliEntry]) {
    entries.sort_by(|a, b| {
        let ap = b.pinned.cmp(&a.pinned);
        let rank = |s: &Option<CliStatus>| s.as_ref().map_or(10, |s| s.rank());
        let sp = rank(&a.status).cmp(&rank(&b.status));
        let ip = b
            .tool
            .installed_at_ms
            .unwrap_or(0)
            .cmp(&a.tool.installed_at_ms.unwrap_or(0));
        ap.then(sp)
            .then(ip)
            .then_with(|| a.tool.name.cmp(&b.tool.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Attribution, CliSource, GitHostKind};

    fn tool(now: u64) -> CliTool {
        CliTool {
            key: "npm:a:a".into(),
            name: "a".into(),
            path: "/bin/a".into(),
            source: CliSource::Npm,
            package: Some("a".into()),
            bins: None,
            version: Some("1.0.0".into()),
            latest: Some("1.0.0".into()),
            checked_at_ms: None,
            cask: false,
            repository: None,
            install_cmd: None,
            installed_at_ms: Some(now - 90 * 24 * 3600 * 1000),
            agent_confidence: None,
            file_size: None,
            code_signed: None,
            login_state: None,
            mcp_servers: None,
            description: None,
            license: None,
            version_history: None,
            used_by: None,
            cli_missing: false,
            attribution: Attribution::unknown(),
        }
    }

    #[test]
    fn version_compare_covers_real_world_shapes() {
        assert_eq!(compare_version("2.97.0", "2.101.0"), Ordering::Less);
        assert_eq!(compare_version("1.2", "1.10"), Ordering::Less);
        assert_eq!(compare_version("0.153.4", "0.160.1"), Ordering::Less);
        assert_eq!(compare_version("1.0.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_version("1.0", "1.0.1"), Ordering::Less);
        assert_eq!(compare_version("1.0", "1.0-beta"), Ordering::Greater);
        assert_eq!(
            compare_version("1.0-alpha.1", "1.0-alpha.2"),
            Ordering::Less
        );
        assert_eq!(compare_version("2", "10"), Ordering::Less);
    }

    #[test]
    fn status_is_version_only_and_none_without_registry() {
        let now: u64 = 10_000_000_000_000;
        let t = tool(now);
        // 已查且一致 → 已是最新（与安装时间无关）
        assert_eq!(compute(&t, None), Some(CliStatus::UpToDate));
        // 未查 → 未检查
        let mut t2 = tool(now);
        t2.latest = None;
        assert_eq!(compute(&t2, None), Some(CliStatus::NotChecked));
        // 本地落后 → 有新版本
        let mut t3 = tool(now);
        t3.latest = Some("2.0.0".into());
        assert_eq!(compute(&t3, None), Some(CliStatus::UpdateAvailable));
        // 刚安装也只按版本说事（时间态已移除）
        let mut t4 = tool(now);
        t4.latest = None;
        t4.installed_at_ms = Some(now - 1000);
        assert_eq!(compute(&t4, None), Some(CliStatus::NotChecked));
        // 无更新源（独立安装、无包名）→ 无状态可陈述
        let mut t5 = t2.clone();
        t5.source = CliSource::Standalone;
        t5.package = None;
        assert_eq!(compute(&t5, None), None);
        // 同样的独立工具配上仓库地址（curl 装的 tapd-cli 场景）→ 版本可查
        let mut t7 = t5.clone();
        t7.repository = Some("https://cnb.cool/tapd.cn/skills/tapd-cli".into());
        assert_eq!(compute(&t7, None), Some(CliStatus::NotChecked));
        assert!(checkable(&t7, effective_repo(&t7, None)));
        // 人工层仓库覆盖自动层
        let user_repo = CliUserEntry {
            repo_url: Some("github.com/o/r".into()),
            ..Default::default()
        };
        assert_eq!(
            version_source(&t7, manual_repo(Some(&user_repo))),
            Some(VersionSource::GitRepo {
                host: GitHostKind::GitHub,
                repo: "o/r".into()
            })
        );
        // npm 系四来源共用 npm registry
        for src in [
            CliSource::Npm,
            CliSource::Pnpm,
            CliSource::Bun,
            CliSource::Npx,
        ] {
            let mut t8 = tool(now);
            t8.source = src;
            assert_eq!(
                version_source(&t8, None),
                Some(VersionSource::NpmRegistry),
                "{src:?} 应查 npm registry"
            );
        }
        // 自定义检查查到最新但本地版本未知 → 无法比对，不出状态
        let mut t6 = t5.clone();
        t6.version = None;
        t6.latest = Some("2.5.0".into());
        assert_eq!(compute(&t6, None), None);
        // 忽略压过一切（即便有新版本）
        let user = CliUserEntry {
            ignored: true,
            ..Default::default()
        };
        assert_eq!(compute(&t3, Some(&user)), Some(CliStatus::Ignored));
    }

    /// 查询源优先级（2026-10-13 GitHub 降级裁定）：人工 repo > 安装通道
    /// 注册表 > 名录 npm 身份 > 自动 repo 兜底。回归锁的靶子是真机事故：
    /// 旧实现 repo 优先，npm 安装的 codex/opencode 被名录仓库带去 GitHub，
    /// GitHub 通道因此从边缘变主流（限流 + DNS 污染的双重受害面）。
    #[test]
    fn version_source_priority_registry_over_auto_repo() {
        let now: u64 = 10_000_000_000_000;
        // ① npm 安装的 codex（名录回填了 repository）→ 注册表压过自动仓库
        let mut t = tool(now);
        t.name = "codex".into();
        t.package = Some("@openai/codex".into());
        t.repository = Some("https://github.com/openai/codex".into());
        let vs = version_source(&t, None).unwrap();
        assert_eq!(vs, VersionSource::NpmRegistry);
        assert_eq!(source_ident(&t, &vs).as_deref(), Some("@openai/codex"));

        // ② standalone 的 codex（无包语义；名录同时有 npm 身份与仓库）
        // → npm 身份优先于自动仓库，ident 回填名录包名
        let mut t2 = tool(now);
        t2.key = "bin:codex:/x/bin".into();
        t2.name = "codex".into();
        t2.source = CliSource::Standalone;
        t2.package = None;
        t2.repository = Some("https://github.com/openai/codex".into());
        let vs2 = version_source(&t2, None).unwrap();
        assert_eq!(vs2, VersionSource::NpmRegistry);
        assert_eq!(source_ident(&t2, &vs2).as_deref(), Some("@openai/codex"));

        // ③ standalone 的 goose（名录无 npm 身份，go install）→ 自动仓库兜底
        let mut t3 = tool(now);
        t3.key = "bin:goose:/x/bin".into();
        t3.name = "goose".into();
        t3.source = CliSource::Standalone;
        t3.package = None;
        t3.repository = Some("https://github.com/block/goose".into());
        assert_eq!(
            version_source(&t3, None),
            Some(VersionSource::GitRepo {
                host: GitHostKind::GitHub,
                repo: "block/goose".into()
            })
        );

        // ④ 无 npm 身份也无仓库（dsh：npm 占位包不收）→ 无更新源
        let mut t4 = t3.clone();
        t4.name = "dsh".into();
        t4.repository = None;
        assert_eq!(version_source(&t4, None), None);

        // ⑤ 改名遗留（@sourcegraph/amp）不映射 npm 身份：冻结旧包会永远
        // 报"已是最新"。bare bin amp → 现役包 @ampcode/cli（改名后的正主）；
        // 旧包名形态照旧按装的包查（诚实：装的是哪个包就比哪个包）
        let mut t5 = t3.clone();
        t5.name = "amp".into();
        let vs5 = version_source(&t5, None).unwrap();
        assert_eq!(vs5, VersionSource::NpmRegistry);
        assert_eq!(source_ident(&t5, &vs5).as_deref(), Some("@ampcode/cli"));
        let mut t5b = tool(now);
        t5b.name = "amp".into();
        t5b.package = Some("@sourcegraph/amp".into());
        let vs5b = version_source(&t5b, None).unwrap();
        assert_eq!(vs5b, VersionSource::NpmRegistry);
        assert_eq!(
            source_ident(&t5b, &vs5b).as_deref(),
            Some("@sourcegraph/amp")
        );

        // ⑥ brew cask 的 claude-code（brew token 非包名）→ 安装通道 cask
        // API 优先（装在哪个通道跟哪个通道的版本，不跨通道查 npm）
        let mut t6 = tool(now);
        t6.key = "brew:claude-code:claude".into();
        t6.name = "claude".into();
        t6.source = CliSource::Homebrew;
        t6.package = Some("claude-code".into());
        t6.cask = true;
        assert_eq!(version_source(&t6, None), Some(VersionSource::BrewCaskApi));

        // ⑦ 人工 repo 终局：压过包语义注册表
        let mut t7 = tool(now);
        t7.package = Some("a".into());
        assert_eq!(
            version_source(&t7, Some("github.com/o/r")),
            Some(VersionSource::GitRepo {
                host: GitHostKind::GitHub,
                repo: "o/r".into()
            })
        );

        // ⑧ standalone 的 claude（curl|sh）→ 名录 npm 身份（bin 名映射
        // @anthropic-ai/claude-code——claude-code 仓库私有，GitHub 通道本来
        // 就无解，npm 是唯一匿名可达的权威源）
        let mut t8 = tool(now);
        t8.key = "bin:claude:/x/bin".into();
        t8.name = "claude".into();
        t8.source = CliSource::Standalone;
        t8.package = None;
        let vs8 = version_source(&t8, None).unwrap();
        assert_eq!(vs8, VersionSource::NpmRegistry);
        assert_eq!(
            source_ident(&t8, &vs8).as_deref(),
            Some("@anthropic-ai/claude-code")
        );
    }

    #[test]
    fn sort_pinned_then_status_then_install_recency() {
        use crate::cli::CliEntry;
        let mk = |name: &str, pinned: bool, status: Option<CliStatus>, installed: Option<u64>| {
            CliEntry {
                tool: CliTool {
                    key: format!("k{name}"),
                    name: name.into(),
                    path: String::new(),
                    source: CliSource::Npm,
                    package: None,
                    bins: None,
                    version: None,
                    latest: None,
                    checked_at_ms: None,
                    repository: None,
                    install_cmd: None,
                    installed_at_ms: installed,
                    cask: false,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                    login_state: None,
                    mcp_servers: None,
                    description: None,
                    license: None,
                    version_history: None,
                    used_by: None,
                    cli_missing: false,
                    attribution: Attribution::unknown(),
                },
                status,
                checkable: status.is_some(),
                version_source: None,
                source_ident: None,
                repo_url: None,
                note: None,
                pinned,
                check_cmd: None,
                update_cmd: None,
                kind: None,
            }
        };
        let mut v = vec![
            mk("old", false, Some(CliStatus::NotChecked), Some(100)),
            mk("upd", false, Some(CliStatus::UpdateAvailable), Some(50)),
            mk("pin-me", true, Some(CliStatus::UpToDate), None),
            mk("new", false, Some(CliStatus::NotChecked), Some(900)),
            mk("none", false, None, Some(300)),
        ];
        sort_entries(&mut v);
        let names: Vec<&str> = v.iter().map(|e| e.tool.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["pin-me", "upd", "new", "old", "none"],
            "无状态沉底"
        );
    }
}
