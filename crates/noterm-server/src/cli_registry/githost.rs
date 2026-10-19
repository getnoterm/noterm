//! Git-hosted repo adapter: latest-version queries for GitHub Releases /
//! CNB / any git host.
//!
//! Two channels (the server-side landing of "install source decoupled
//! from version source"):
//! - **GitHub**: the REST API `releases/latest` as primary (60
//!   req/hour/IP unauthenticated, 5000/hour with a token —
//!   `NOTERM_GITHUB_TOKEN`), falling back to ls-remote on failure (still
//!   yields results under rate limiting);
//! - **CNB / any git host**: `git ls-remote --tags` as the universal
//!   fallback — works against any git host (Gitee, self-hosted GitLab,
//!   one code path), no per-host API adapter needed. The tag list is
//!   sorted locally and the max picked (`compare_version`, pre-release
//!   semantics included).
//!
//! Two shapes of the repo field (distinguished by host kind, see engine
//! `parse_repo_url`): GitHub/Cnb = `owner/path` (for API paths); Git = a
//! full URL (used directly by ls-remote).

use std::cmp::Ordering;

use noterm_engine::GitHostKind;
use noterm_engine::cli::status::compare_version;

/// Per-ls-remote timeout: ref negotiation with huge repos is
/// occasionally slow and must not sink the whole batch
const LS_REMOTE_TIMEOUT_SECS: u64 = 10;

/// GitHub: `GET {api}/repos/{repo}/releases/latest` → `tag_name`.
/// 404 (no release) / rate limit / network failure → None (the caller
/// decides whether to fall back to ls-remote).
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
    // Capped read (same cap as npm/crates/brew): abnormally huge
    // responses count as failures
    let bytes = super::read_body_capped(resp).await.ok()?;
    let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    body["tag_name"].as_str().and_then(tag_to_version)
}

/// ls-remote stdout cap: a normal response is a few hundred ref lines (a
/// few tens of KB at most); over the cap counts as failure — the timeout
/// bounds duration, not traffic, so a malicious/abnormal repo must not
/// be able to blow up memory
const MAX_LS_OUTPUT: usize = 1024 * 1024;

/// Any git host: `git ls-remote --tags --refs` fetches the tag list; the
/// max version wins. `--refs` filters out annotated tags' `^{}` peel
/// lines. git missing / repo unreachable → None.
async fn git_tags_latest(url: &str) -> Option<String> {
    use tokio::io::AsyncReadExt as _;
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(["ls-remote", "--tags", "--refs", url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    // Proxy environment injection: git uses libcurl and honors
    // http_proxy/https_proxy — GitHub is often unreachable directly on CN
    // networks; if ls-remote works in the terminal, a proxy is present
    for (k, v) in noterm_engine::proxy::child_env_vars().await {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // Read cap + 1 byte: reading MAX+1 proves the output is over the
    // cap. The timeout still guards (read_to_end never returns if the
    // child hangs without closing the pipe); both failure paths —
    // timeout and over-cap — kill first, then reap with a bounded wait:
    // kill_on_drop only fires on drop, and a pending wait must not hang
    // forever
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
    // Normal path: once the read is exhausted the child has finished;
    // wait only reaps (the timeout is a pathological backstop)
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

/// Pick the latest from a set of tag versions: **prefer stable** (no `-`
/// pre-release suffix) — a pre-release only wins when the repo has
/// published nothing but beta tags. GitHub's `releases/latest` never
/// returns a prerelease, and the ls-remote fallback must match that
/// semantics, or users would be lured into installing betas by "update
/// available → 1.0.63-beta.3" (a real-world case).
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

/// Query entry point: dispatch by host (the two repo-field shapes are
/// documented in the module header)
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
        // Generic host: repo is already a full URL, used directly by
        // ls-remote
        GitHostKind::Git => git_tags_latest(repo).await,
    }
}

/// git tag → version: take from the first "digit or v+digit" position
/// and require dotted digits ("v1.4.0" → "1.4.0"; "tapd-cli-v1.4.0" →
/// "1.4.0"; "release-2.0" → "2.0"; suffixes kept — "v1.4.0-rc1" →
/// "1.4.0-rc1", which compare_version's pre-release semantics handles).
/// Non-version shapes ("latest", "main", "2024-Q1") → None; never guess.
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
        // Pre-release suffixes are kept (compare_version orders them
        // below the stable release)
        assert_eq!(tag_to_version("v1.4.0-rc1").as_deref(), Some("1.4.0-rc1"));
        // Non-version shapes are not guessed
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
            "tag ordering relies on compare_version's numeric semantics"
        );
    }

    /// Pre-release tags never preempt a stable one; a pre-release is
    /// used only when the repo has published nothing else
    #[test]
    fn latest_picking_prefers_stable_over_prerelease() {
        // Stable and beta coexist → pick the max stable (even a higher
        // beta.3 does not win)
        assert_eq!(
            pick_latest_version(["1.0.60", "1.0.63-beta.3", "1.0.62"].map(str::to_string))
                .as_deref(),
            Some("1.0.62")
        );
        // Only pre-release tags → pick the max pre-release (honest: it
        // is the newest installable; pre-releases compare normally among
        // themselves, 1.0.64-rc.1 > 1.0.63-beta.3)
        assert_eq!(
            pick_latest_version(
                ["1.0.63-beta.2", "1.0.63-beta.3", "1.0.64-rc.1"].map(str::to_string)
            )
            .as_deref(),
            Some("1.0.64-rc.1")
        );
        // Any stable release beats pre-releases (old stable + new beta →
        // the stable is the latest)
        assert_eq!(
            pick_latest_version(["1.0.60", "1.0.63-beta.2", "1.0.63-beta.3"].map(str::to_string))
                .as_deref(),
            Some("1.0.60")
        );
        assert_eq!(pick_latest_version(Vec::new()), None);
    }
}
