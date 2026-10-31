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
//!   filtered to the repo's own tags (`tag_version_for_repo` — a
//!   monorepo tags its sub-projects too), sorted locally and the max
//!   picked (`compare_version`, pre-release semantics included).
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
/// decides whether to fall back to ls-remote). Every failure is logged
/// with its cause: the fallback answers from a different source, and
/// a wrong "update available" is otherwise untraceable on a real machine.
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
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cli latest: GitHub releases/latest {repo}: request failed ({e})");
            return None;
        }
    };
    let status = resp.status();
    if !status.is_success() {
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        // Anonymous quota is 60/h per egress IP (shared behind a company
        // proxy); the exhausted shape is the one worth naming
        let exhausted = header("x-ratelimit-remaining").as_deref() == Some("0");
        let note = if exhausted {
            let reset = header("x-ratelimit-reset").unwrap_or_default();
            format!(
                " (rate limit exhausted, resets at epoch {reset}; NOTERM_GITHUB_TOKEN raises it)"
            )
        } else {
            String::new()
        };
        eprintln!("cli latest: GitHub releases/latest {repo}: HTTP {status}{note}");
        return None;
    }
    // Capped read (same cap as npm/crates/brew): abnormally huge
    // responses count as failures
    let bytes = super::read_body_capped(resp).await.ok()?;
    let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let version = body["tag_name"].as_str().and_then(tag_to_version);
    if version.is_none() {
        eprintln!("cli latest: GitHub releases/latest {repo}: tag has no version shape");
    }
    version
}

/// ls-remote stdout cap: a normal response is a few hundred ref lines (a
/// few tens of KB at most); over the cap counts as failure — the timeout
/// bounds duration, not traffic, so a malicious/abnormal repo must not
/// be able to blow up memory
const MAX_LS_OUTPUT: usize = 1024 * 1024;

/// Any git host: `git ls-remote --tags --refs` fetches the tag list; the
/// max version among the tags that belong to `repo_name` wins (see
/// `tag_version_for_repo`). `--refs` filters out annotated tags' `^{}`
/// peel lines. git missing / repo unreachable → None.
async fn git_tags_latest(url: &str, repo_name: &str) -> Option<String> {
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
        refname
            .strip_prefix("refs/tags/")
            .and_then(|tag| tag_version_for_repo(tag, repo_name))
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
    let name = repo_basename(repo);
    match kind {
        GitHostKind::GitHub => match github_latest(http, github_api, github_token, repo).await {
            Some(v) => Some(v),
            None => {
                let v = git_tags_latest(&format!("https://github.com/{repo}.git"), &name).await;
                if v.is_none() {
                    eprintln!(
                        "cli latest: {repo}: ls-remote fallback has no tag for the repo itself; previous answer kept"
                    );
                }
                v
            }
        },
        GitHostKind::Cnb => git_tags_latest(&format!("https://cnb.cool/{repo}.git"), &name).await,
        // Generic host: repo is already a full URL, used directly by
        // ls-remote
        GitHostKind::Git => git_tags_latest(repo, &name).await,
    }
}

/// Project name from the repo field — `owner/path` or a full URL → the
/// last path segment without a `.git` suffix. It anchors the tag
/// prefix match in `tag_version_for_repo`.
fn repo_basename(repo: &str) -> String {
    let trimmed = repo.trim().trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
    last.strip_suffix(".git").unwrap_or(last).to_string()
}

/// Tag prefixes that name no project: a repo tagging `release-2.0` is
/// still tagging itself
const NEUTRAL_PREFIXES: &[&str] = &["release", "rel", "version", "ver"];

/// Lowercase alphanumerics only, so `tapd-cli-` and `tapd_cli` compare
/// equal and separators never decide a match
fn alnum_lower(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Version of a tag **only if the tag belongs to the repo itself**. A
/// tag list is uncurated (unlike `releases/latest`): a monorepo tags
/// its sub-projects too (`artifact-runtime-v2.4.0`, `python-v0.154.0`
/// next to `rust-v0.165.0`), and taking the max over every tag reports
/// a sibling's version as the tool's. Accepted: a bare version
/// (`v1.4.0` / `1.4.0`), a neutral prefix (`release-2.0`), or a prefix
/// that names the repo (`tapd-cli-v1.4.0` under `.../tapd-cli`; either
/// side containing the other counts, with prefixes under three
/// characters required to match exactly). Everything else is dropped —
/// no answer beats a wrong one.
fn tag_version_for_repo(tag: &str, repo_name: &str) -> Option<String> {
    let (prefix, version) = split_tag(tag)?;
    let p = alnum_lower(&prefix);
    if p.is_empty() || NEUTRAL_PREFIXES.contains(&p.as_str()) {
        return Some(version);
    }
    let r = alnum_lower(repo_name);
    if r.is_empty() {
        return None;
    }
    let (short, long) = if p.len() <= r.len() {
        (&p, &r)
    } else {
        (&r, &p)
    };
    let accepted = if short.len() >= 3 {
        long.contains(short.as_str())
    } else {
        p == r
    };
    accepted.then_some(version)
}

/// git tag → version: take from the first "digit or v+digit" position
/// and require dotted digits ("v1.4.0" → "1.4.0"; "tapd-cli-v1.4.0" →
/// "1.4.0"; "release-2.0" → "2.0"; suffixes kept — "v1.4.0-rc1" →
/// "1.4.0-rc1", which compare_version's pre-release semantics handles).
/// Non-version shapes ("latest", "main", "2024-Q1") → None; never guess.
fn tag_to_version(tag: &str) -> Option<String> {
    split_tag(tag).map(|(_, version)| version)
}

/// The split behind `tag_to_version`: (prefix before the version, the
/// version itself)
fn split_tag(tag: &str) -> Option<(String, String)> {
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
            let prefix: String = chars[..i].iter().collect();
            return Some((prefix, cand));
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

    /// An ls-remote tag list is uncurated: only tags that belong to the
    /// repo itself may answer, or a monorepo's sibling tag becomes the
    /// tool's "latest" (openai/codex really tags `artifact-runtime-v2.4.0`
    /// beside `rust-v0.165.0`, and 2.4.0 showed up as a codex update)
    #[test]
    fn tag_versions_are_filtered_by_repo_name() {
        // Bare versions always belong to the repo
        assert_eq!(
            tag_version_for_repo("v2.2.0", "opencode").as_deref(),
            Some("2.2.0")
        );
        assert_eq!(
            tag_version_for_repo("1.2.3", "anything").as_deref(),
            Some("1.2.3")
        );
        // A prefix naming the repo passes (cnb tapd-cli style), separators ignored
        assert_eq!(
            tag_version_for_repo("tapd-cli-v1.4.0", "tapd-cli").as_deref(),
            Some("1.4.0")
        );
        assert_eq!(
            tag_version_for_repo("tapd_cli/1.4.0", "tapd-cli").as_deref(),
            Some("1.4.0")
        );
        assert_eq!(
            tag_version_for_repo("codex-cli-v2.4.0", "codex").as_deref(),
            Some("2.4.0")
        );
        // Neutral release prefixes name no sibling
        assert_eq!(
            tag_version_for_repo("release-2.0", "whatever").as_deref(),
            Some("2.0")
        );
        // Monorepo sibling tags are dropped (real openai/codex and
        // anomalyco/opencode shapes)
        assert_eq!(
            tag_version_for_repo("artifact-runtime-v2.4.0", "codex"),
            None
        );
        assert_eq!(tag_version_for_repo("rusty-v8-v146.4.0", "codex"), None);
        assert_eq!(tag_version_for_repo("python-v0.154.0", "codex"), None);
        assert_eq!(tag_version_for_repo("vscode-v1.0.0", "opencode"), None);
        // The CLI's own `rust-v` line names a language, not the repo: the
        // fallback stays silent for it and releases/latest remains the
        // only source — silence beats a sibling's number
        assert_eq!(tag_version_for_repo("rust-v0.165.0", "codex"), None);
        // Prefixes under three characters must match exactly
        assert_eq!(tag_version_for_repo("x-v1.0.0", "codex"), None);
        assert_eq!(
            tag_version_for_repo("go-v1.0.0", "go").as_deref(),
            Some("1.0.0")
        );
        // Non-version tags stay out regardless of prefix
        assert_eq!(tag_version_for_repo("codex-latest", "codex"), None);
    }

    #[test]
    fn repo_basename_shapes() {
        assert_eq!(repo_basename("openai/codex"), "codex");
        assert_eq!(repo_basename("tapd.cn/skills/tapd-cli"), "tapd-cli");
        assert_eq!(
            repo_basename("https://gitlab.example.com/group/polar-agent-squad.git"),
            "polar-agent-squad"
        );
        assert_eq!(repo_basename("https://github.com/owner/repo/"), "repo");
        assert_eq!(repo_basename("git@github.com:owner/repo.git"), "repo");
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
