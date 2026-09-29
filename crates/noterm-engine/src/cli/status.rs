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

/// 最新版本的查询源——**安装来源与版本来源解耦的单点**：
/// - 配置了仓库地址（人工确认或 curl|sh 归因推断）→ GitHost，与安装方式无关；
/// - 否则按包语义分派注册表（npm 系四来源共用 npm registry）；
/// - 都没有 → None（"未检查"都是谎话，不出状态）。
pub fn version_source(tool: &CliTool, repo_url: Option<&str>) -> Option<VersionSource> {
    if let Some((host, repo)) = repo_url.and_then(super::parse_repo_url) {
        return Some(VersionSource::GitRepo { host, repo });
    }
    // 注册表通道需要包语义（无包名的独立工具没有可查的登记处）
    if !tool
        .package
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty())
    {
        return None;
    }
    match tool.source {
        CliSource::Homebrew => Some(if tool.cask {
            VersionSource::BrewCaskApi
        } else {
            VersionSource::BrewApi
        }),
        CliSource::Npm | CliSource::Pnpm | CliSource::Bun | CliSource::Npx => {
            Some(VersionSource::NpmRegistry)
        }
        CliSource::Cargo => Some(VersionSource::CratesIo),
        _ => None,
    }
}

/// 是否有更新源可查（注册表或 git 仓库）。独立/pipx/go/未知来源默认没有，
/// 但配置仓库地址后即有——版本追踪与安装来源解耦。
pub fn checkable(tool: &CliTool, repo_url: Option<&str>) -> bool {
    version_source(tool, repo_url).is_some()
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
        (_, None) if checkable(tool, effective_repo(tool, user)) => Some(CliStatus::NotChecked),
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
            version_source(&t7, effective_repo(&t7, Some(&user_repo))),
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
                    attribution: Attribution::unknown(),
                },
                status,
                checkable: status.is_some(),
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
