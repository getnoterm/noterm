//! git 托管仓库适配器：GitHub Releases / CNB / 任意 git 主机的最新版查询。
//!
//! 两条通道（2026-09 架构定案"安装来源与版本来源解耦"的 server 侧落地）：
//! - **GitHub**：REST API `releases/latest`（未认证 60 次/时/IP，token 可提至
//!   5000/时——`NOTERM_GITHUB_TOKEN`）为主，失败兜底 ls-remote（限流下仍出结果）；
//! - **CNB / 任意 git 主机**：`git ls-remote --tags` 通用兜底——对任何 git
//!   host 都生效（Gitee、自建 GitLab 一套代码），无需各写一份 API 适配。
//!   tag 列表自己排序取最大（`compare_version`，pre-release 语义已有）。
//!
//! repo 字段的两态（由 host kind 区分，见 engine `parse_repo_url`）：
//! GitHub/Cnb = `owner/path`（API 拼接用）；Git = 完整 URL（ls-remote 直用）。

use std::cmp::Ordering;

use noterm_engine::GitHostKind;
use noterm_engine::cli::status::compare_version;

/// 单次 ls-remote 上限：大仓库的 ref 协商偶发慢，不能拖垮整批
const LS_REMOTE_TIMEOUT_SECS: u64 = 10;

/// GitHub：`GET {api}/repos/{repo}/releases/latest` → `tag_name`。
/// 404（无 release）/限流/网络失败 → None（调用方决定是否走 ls-remote 兜底）。
async fn github_latest(
    http: &reqwest::Client,
    api_base: &str,
    token: Option<&str>,
    repo: &str,
) -> Option<String> {
    let mut req = http
        .get(format!("{api_base}/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json");
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: serde_json::Value = resp.json().await.ok()?;
    body["tag_name"].as_str().and_then(tag_to_version)
}

/// 任意 git 主机：`git ls-remote --tags --refs` 取 tag 列表，版本最大者即最新。
/// `--refs` 滤掉 annotated tag 的 `^{}` 展开行。git 不在 / 仓库不可达 → None。
async fn git_tags_latest(url: &str) -> Option<String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(LS_REMOTE_TIMEOUT_SECS),
        tokio::process::Command::new("git")
            .args(["ls-remote", "--tags", "--refs", url])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let versions = text.lines().filter_map(|line| {
        let (_, refname) = line.split_once('\t')?;
        refname.strip_prefix("refs/tags/").and_then(tag_to_version)
    });
    pick_latest_version(versions)
}

/// 从 tag 版本集合里选最新：**优先稳定版**（不含 `-` 预发布后缀）——
/// 仓库只发过 beta tag 时才把预发布当最新。GitHub API 的 `releases/latest`
/// 本就不返回 prerelease，ls-remote 兜底必须对齐这个语义，否则用户会被
/// "有新版本 → 1.0.63-beta.3" 引去装 beta（真机 dws 案例）。
fn pick_latest_version(versions: impl IntoIterator<Item = String>) -> Option<String> {
    let mut best_stable: Option<String> = None;
    let mut best_any: Option<String> = None;
    let better = |v: &str, b: &Option<String>| {
        b.as_ref()
            .is_none_or(|x| compare_version(v, x) == Ordering::Greater)
    };
    for v in versions {
        if !v.contains('-') && better(&v, &best_stable) {
            best_stable = Some(v.clone());
        }
        if better(&v, &best_any) {
            best_any = Some(v);
        }
    }
    best_stable.or(best_any)
}

/// 查询入口：按 host 分派（repo 字段两态的语义见模块头注释）
pub(crate) async fn fetch_latest(
    http: &reqwest::Client,
    kind: &GitHostKind,
    repo: &str,
    github_api: &str,
    github_token: Option<&str>,
) -> Option<String> {
    match kind {
        GitHostKind::GitHub => match github_latest(http, github_api, github_token, repo).await {
            Some(v) => Some(v),
            None => git_tags_latest(&format!("https://github.com/{repo}.git")).await,
        },
        GitHostKind::Cnb => git_tags_latest(&format!("https://cnb.cool/{repo}.git")).await,
        // 通用 host：repo 已是完整 URL，ls-remote 直用
        GitHostKind::Git => git_tags_latest(repo).await,
    }
}

/// git tag → 版本号：从首个"数字或 v+数字"处截取并要求含点分数字
/// （"v1.4.0" → "1.4.0"；"tapd-cli-v1.4.0" → "1.4.0"；"release-2.0" → "2.0"；
/// 后缀保留——"v1.4.0-rc1" → "1.4.0-rc1"，compare_version 的 pre-release 语义
/// 接得住）。无版本形状（"latest"、"main"、"2024-Q1"）→ None，不硬猜。
fn tag_to_version(tag: &str) -> Option<String> {
    let t = tag.trim();
    let chars: Vec<char> = t.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        let starts_version = c.is_ascii_digit()
            || matches!(c, 'v' | 'V') && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
        if !starts_version {
            continue;
        }
        let cand: String = if c.is_ascii_digit() {
            chars[i..].iter().collect()
        } else {
            chars[i + 1..].iter().collect()
        };
        if cand.split('.').count() > 1 && cand.len() <= 32 && !cand.contains(' ') {
            return Some(cand);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_to_versions() {
        assert_eq!(tag_to_version("v1.4.0").as_deref(), Some("1.4.0"));
        assert_eq!(tag_to_version("1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(tag_to_version("tapd-cli-v1.4.0").as_deref(), Some("1.4.0"));
        assert_eq!(tag_to_version("release-2.0").as_deref(), Some("2.0"));
        // pre-release 后缀保留（compare_version 判它小于正式版）
        assert_eq!(tag_to_version("v1.4.0-rc1").as_deref(), Some("1.4.0-rc1"));
        // 非版本形状不硬猜
        assert_eq!(tag_to_version("latest"), None);
        assert_eq!(tag_to_version("main"), None);
        assert_eq!(tag_to_version("2024-Q1"), None);
        assert_eq!(tag_to_version(""), None);
    }

    #[test]
    fn latest_tag_picking_prefers_max() {
        assert_eq!(
            compare_version("1.10.0", "1.9.2"),
            Ordering::Greater,
            "tag 排序依赖 compare_version 的数值语义"
        );
    }

    /// 预发布 tag 不抢占稳定版；仓库只发过预发布时才用预发布
    #[test]
    fn latest_picking_prefers_stable_over_prerelease() {
        // 稳定与 beta 并存 → 取最大稳定版（beta.3 版本号再高也不抢）
        assert_eq!(
            pick_latest_version(["1.0.60", "1.0.63-beta.3", "1.0.62"].map(str::to_string))
                .as_deref(),
            Some("1.0.62")
        );
        // 只有预发布 tag → 取最大预发布（诚实：它就是能装的最新版；
        // 预发布之间正常比版本号，1.0.64-rc.1 > 1.0.63-beta.3）
        assert_eq!(
            pick_latest_version(
                ["1.0.63-beta.2", "1.0.63-beta.3", "1.0.64-rc.1"].map(str::to_string)
            )
            .as_deref(),
            Some("1.0.64-rc.1")
        );
        // 有任何稳定版就不推预发布（老稳定 + 新 beta → 稳定版即最新）
        assert_eq!(
            pick_latest_version(["1.0.60", "1.0.63-beta.2", "1.0.63-beta.3"].map(str::to_string))
                .as_deref(),
            Some("1.0.60")
        );
        assert_eq!(pick_latest_version(Vec::new()), None);
    }
}
