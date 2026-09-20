//! 工具状态机：六态人话状态、版本比较与清单排序。
//!
//! 状态判定是引擎单点（GUI/HTTP/MCP 三路消费同一结果，不出现第二份实现）。
//! 优先级（高 → 低）：已忽略 > 有新版本 > 刚装好 > 很少使用 > 已是最新 > 未检查。

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use super::{CliTool, CliUserEntry};

/// 距安装时间多少天内算「刚装好」
pub const RECENTLY_INSTALLED_MS: u64 = 7 * 24 * 3600 * 1000;
/// 最近使用超过多少天算「很少使用」（有 last_used 才判，无则不猜）
pub const RARELY_USED_MS: u64 = 30 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliStatus {
    UpdateAvailable,
    RecentlyInstalled,
    RarelyUsed,
    UpToDate,
    NotChecked,
    Ignored,
}

impl CliStatus {
    /// 排序优先级（数值小在前）
    pub fn rank(self) -> u8 {
        match self {
            Self::UpdateAvailable => 1,
            Self::RecentlyInstalled => 2,
            Self::RarelyUsed => 3,
            Self::UpToDate => 4,
            Self::NotChecked => 5,
            Self::Ignored => 9,
        }
    }
}

/// 合并人工层后的状态判定。ignored 人工标记压过一切（跳过检查与建议）。
pub fn compute(tool: &CliTool, user: Option<&CliUserEntry>, now_ms: u64) -> CliStatus {
    if user.is_some_and(|u| u.ignored) {
        return CliStatus::Ignored;
    }
    if let (Some(v), Some(l)) = (&tool.version, &tool.latest)
        && compare_version(v, l) == Ordering::Less
    {
        return CliStatus::UpdateAvailable;
    }
    if let Some(installed) = tool.installed_at_ms
        && now_ms.saturating_sub(installed) <= RECENTLY_INSTALLED_MS
    {
        return CliStatus::RecentlyInstalled;
    }
    if let Some(used) = tool.last_used_at_ms
        && now_ms.saturating_sub(used) >= RARELY_USED_MS
    {
        return CliStatus::RarelyUsed;
    }
    if tool.latest.is_some() {
        CliStatus::UpToDate
    } else {
        CliStatus::NotChecked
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

/// 快照排序：置顶 > 状态优先级 > 最近使用倒序（未知沉底）> 名称字典序
pub fn sort_entries(entries: &mut [super::CliEntry]) {
    entries.sort_by(|a, b| {
        let ap = b.pinned.cmp(&a.pinned);
        let sp = a.status.rank().cmp(&b.status.rank());
        let up = b
            .tool
            .last_used_at_ms
            .unwrap_or(0)
            .cmp(&a.tool.last_used_at_ms.unwrap_or(0));
        ap.then(sp)
            .then(up)
            .then_with(|| a.tool.name.cmp(&b.tool.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Attribution, CliSource};

    fn tool(now: u64) -> CliTool {
        CliTool {
            key: "npm:a:a".into(),
            name: "a".into(),
            path: "/bin/a".into(),
            source: CliSource::Npm,
            package: Some("a".into()),
            version: Some("1.0.0".into()),
            latest: Some("1.0.0".into()),
            installed_at_ms: Some(now - 90 * 24 * 3600 * 1000),
            last_used_at_ms: Some(now - 60_000),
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
    fn status_priority() {
        let now: u64 = 10_000_000_000_000;
        let t = tool(now);
        // 已查且一致 → 已是最新
        assert_eq!(compute(&t, None, now), CliStatus::UpToDate);
        // 未查 → 未检查
        let mut t2 = tool(now);
        t2.latest = None;
        assert_eq!(compute(&t2, None, now), CliStatus::NotChecked);
        // 本地落后 → 有新版本（压过刚装好/很少使用）
        let mut t3 = tool(now);
        t3.latest = Some("2.0.0".into());
        t3.installed_at_ms = Some(now - 1000);
        t3.last_used_at_ms = Some(now - 40 * 24 * 3600 * 1000);
        assert_eq!(compute(&t3, None, now), CliStatus::UpdateAvailable);
        // 刚装好（7 天内）压过很少使用
        let mut t4 = tool(now);
        t4.installed_at_ms = Some(now - 3 * 24 * 3600 * 1000);
        t4.last_used_at_ms = Some(now - 40 * 24 * 3600 * 1000);
        assert_eq!(compute(&t4, None, now), CliStatus::RecentlyInstalled);
        // 30 天未用 → 很少使用
        let mut t5 = tool(now);
        t5.installed_at_ms = Some(now - 90 * 24 * 3600 * 1000);
        t5.last_used_at_ms = Some(now - 31 * 24 * 3600 * 1000);
        assert_eq!(compute(&t5, None, now), CliStatus::RarelyUsed);
        // 无 last_used 不猜
        let mut t6 = t5.clone();
        t6.last_used_at_ms = None;
        assert_eq!(compute(&t6, None, now), CliStatus::UpToDate);
        // 忽略压过一切（即便有新版本）
        let user = CliUserEntry {
            ignored: true,
            ..Default::default()
        };
        assert_eq!(compute(&t3, Some(&user), now), CliStatus::Ignored);
    }

    #[test]
    fn sort_pinned_then_status_then_recency() {
        use crate::cli::CliEntry;
        let mk = |name: &str, pinned: bool, status: CliStatus, used: Option<u64>| CliEntry {
            tool: CliTool {
                key: format!("k{name}"),
                name: name.into(),
                path: String::new(),
                source: CliSource::Npm,
                package: None,
                version: None,
                latest: None,
                installed_at_ms: None,
                last_used_at_ms: used,
                attribution: Attribution::unknown(),
            },
            status,
            note: None,
            pinned,
        };
        let mut v = vec![
            mk("z-old", false, CliStatus::RarelyUsed, Some(100)),
            mk("upd", false, CliStatus::UpdateAvailable, Some(50)),
            mk("pin-me", true, CliStatus::UpToDate, None),
            mk("a-old", false, CliStatus::RarelyUsed, Some(900)),
        ];
        sort_entries(&mut v);
        let names: Vec<&str> = v.iter().map(|e| e.tool.name.as_str()).collect();
        assert_eq!(names, vec!["pin-me", "upd", "a-old", "z-old"]);
    }
}
