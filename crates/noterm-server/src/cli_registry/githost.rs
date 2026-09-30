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
    // 有界读（与 npm/crates/brew 同一上限）：异常超大应答按失败处理
    let bytes = super::read_body_capped(resp).await.ok()?;
    let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    body["tag_name"].as_str().and_then(tag_to_version)
}

/// ls-remote stdout 上限：正常应答是几百行 refs（几十 KB 顶天）；超限按
/// 失败处理——超时只限时长不限流量，恶意/异常仓库不能把内存灌爆
const MAX_LS_OUTPUT: usize = 1024 * 1024;

/// 任意 git 主机：`git ls-remote --tags --refs` 取 tag 列表，版本最大者即最新。
/// `--refs` 滤掉 annotated tag 的 `^{}` 展开行。git 不在 / 仓库不可达 → None。
async fn git_tags_latest(url: &str) -> Option<String> {
    use tokio::io::AsyncReadExt as _;
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(["ls-remote", "--tags", "--refs", url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // 读上限 +1 字节：能读到 MAX+1 即证明输出超限。超时仍然兜底（子进程
    // 挂住不关管道时 read_to_end 永不返回）；超时/超限两条失败路径都
    // 先杀再限时收尸——kill_on_drop 只在 drop 时兜底，等待中的 wait 不能挂死
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(LS_REMOTE_TIMEOUT_SECS),
        async {
            let mut out = Vec::new();
            let mut limited = (&mut stdout).take((MAX_LS_OUTPUT + 1) as u64);
            let n = limited.read_to_end(&mut out).await.ok()?;
            Some((n, out))
        },
    )
    .await;
    drop(stdout);
    let (n, out) = match read {
        Ok(Some(pair)) => pair,
        _ => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()).await;
            return None;
        }
    };
    if n > MAX_LS_OUTPUT {
        let _ = child.start_kill();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()).await;
        return None;
    }
    // 正常路径：读尽即子进程已收尾，wait 只做收割（超时为病态兜底）
    let status = match tokio::time::timeout(
        std::time::Duration::from_secs(LS_REMOTE_TIMEOUT_SECS),
        child.wait(),
    )
    .await
    {
        Ok(Ok(st)) => st,
        _ => return None,
    };
    if !status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out);
    let versions = text.lines().filter_map(|line| {
        let (_, refname) = line.split_once('\t')?;
        refname.strip_prefix("refs/tags/").and_then(tag_to_version)
    });
    pick_latest_version(versions)
}

/// GitHub Releases 逐版摘要（P2，仅 GitHub 路线——CNB/通用 git 主机无统一
/// releases API，诚实降级）：`GET {api}/repos/{repo}/releases?per_page=30`
/// → 逐条 `tag_name`（复用 [`tag_to_version`] 归一）+ `body` 首个非空行摘要。
/// prerelease 跳过（对齐 [`pick_latest_version`] 不抢预发布的既有裁定）。
/// **限流**：与 `releases/latest` 同一配额（未认证 60 次/时/IP，token 5000/时
/// ——`NOTERM_GITHUB_TOKEN`），per_page=30 封顶单次成本。**缺席语义**：404
/// （仓库无 release）/403（限流）/网络失败/无一条可解析 → None——不失败不
/// 重试，latest/history 的确定性答案不受累，摘要缺席不阻塞时间线。
/// releases 拉取三态：Notes=拿到；Absent=404/网络/解析失败（缺席，不退避）；
/// RateLimited=403（配额尽，调用方应退避一段时间再试）
pub(crate) enum ReleasesOutcome {
    Notes(Vec<noterm_engine::ReleaseNote>),
    Absent,
    RateLimited,
}

pub(crate) async fn github_release_notes(
    http: &reqwest::Client,
    api_base: &str,
    token: Option<&str>,
    repo: &str,
) -> ReleasesOutcome {
    let mut req = http
        .get(format!("{api_base}/repos/{repo}/releases?per_page=30"))
        .header("Accept", "application/vnd.github+json");
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(_) => return ReleasesOutcome::Absent,
    };
    if resp.status().as_u16() == 403 {
        return ReleasesOutcome::RateLimited;
    }
    if !resp.status().is_success() {
        return ReleasesOutcome::Absent;
    }
    // 有界读（与 releases/latest 同一上限）
    let bytes = match super::read_body_capped(resp).await {
        Ok(b) => b,
        Err(_) => return ReleasesOutcome::Absent,
    };
    let body: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(_) => return ReleasesOutcome::Absent,
    };
    let Some(releases) = body.as_array() else {
        return ReleasesOutcome::Absent;
    };
    let notes = releases
        .iter()
        // prerelease 不进摘要（与最新版判定的既有语义对齐）
        .filter(|r| !r["prerelease"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            Some(noterm_engine::ReleaseNote {
                version: tag_to_version(r["tag_name"].as_str()?)?,
                summary: release_body_summary(r["body"].as_str()?)?,
            })
        })
        .collect::<Vec<_>>();
    if notes.is_empty() {
        ReleasesOutcome::Absent
    } else {
        ReleasesOutcome::Notes(notes)
    }
}

/// release body → 单行摘要：首个非空行，剥离 markdown 链接语法
/// （`[text](url)` → text），collapse 空白，截断 140 字符。全空/剥完为空
/// → None（没有值得展示的内容，不硬造）
fn release_body_summary(body: &str) -> Option<String> {
    let first = body.lines().map(str::trim).find(|l| !l.is_empty())?;
    let stripped = strip_markdown_links(first);
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    // 字符级截断（CJK 友好），140 上限与时间线单行展示匹配
    if collapsed.chars().count() <= 140 {
        Some(collapsed)
    } else {
        Some(collapsed.chars().take(140).collect())
    }
}

/// `[text](url)` → text 的扫描剥离（不引 regex 依赖；嵌套/畸形片段原样保留）
fn strip_markdown_links(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '['
            && let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == ']')
            && chars.get(i + 1 + close_rel + 1) == Some(&'(')
            && let Some(paren_rel) = chars[i + 1 + close_rel + 2..]
                .iter()
                .position(|&c| c == ')')
        {
            out.extend(&chars[i + 1..i + 1 + close_rel]);
            i = i + 1 + close_rel + 2 + paren_rel + 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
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

    /// release body 摘要管线：首个非空行 / 剥 markdown 链接 / collapse 空白 /
    /// 140 字符截断；全空 body 不硬造
    #[test]
    fn release_body_summary_pipeline() {
        // 只取首个非空行（不解析 markdown 结构），链接剥成纯文字、行内空白
        // collapse；后续行不进摘要
        let body =
            "\n\n- Fix [crash on start](https://example.com/x) when   path has  spaces\n- More\n";
        assert_eq!(
            release_body_summary(body).as_deref(),
            Some("- Fix crash on start when path has spaces"),
            "首个非空行 + 剥链接 + collapse 空白；不吞后续行，行首符号原样"
        );
        // 首行是 markdown 标题时按原样取（标题标记不是链接，不剥）
        assert_eq!(
            release_body_summary("## Changes\n\n- x\n").as_deref(),
            Some("## Changes")
        );
        // 行内多个链接都剥
        assert_eq!(
            release_body_summary("see [a](https://a) and [b](https://b)").as_deref(),
            Some("see a and b")
        );
        // 截断 140 字符（字符级，CJK 不切坏多字节边界）
        let long = "x".repeat(200);
        let out = release_body_summary(&long).unwrap();
        assert_eq!(out.chars().count(), 140);
        let cjk = "修".repeat(200);
        assert_eq!(release_body_summary(&cjk).unwrap().chars().count(), 140);
        // 空白 → None；整行就是链接时剥出链接文字（非空即摘要）
        assert_eq!(release_body_summary(""), None);
        assert_eq!(release_body_summary("  \n \n"), None);
        assert_eq!(
            release_body_summary("[link](https://x.y)").as_deref(),
            Some("link")
        );
        // 链接文字为空、剥完为空 → None
        assert_eq!(release_body_summary("[](https://x.y)"), None);
        // 畸形链接（无闭括号）原样保留
        assert_eq!(
            release_body_summary("[broken](https://x.y").as_deref(),
            Some("[broken](https://x.y")
        );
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
