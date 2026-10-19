//! Tool status machine: human-readable version status, version
//! comparison, and manifest ordering.
//!
//! Status determination is an engine single point (GUI/HTTP/MCP consume
//! the same result from three directions; no second implementation).
//! Priority (high → low): ignored > update available > up to date > not
//! checked.
//!
//! The "just installed / rarely used" time-based states were removed:
//! time states interfered with version states, and the time evidence
//! (Spotlight last-use) cannot be probed on most machines, let alone
//! assembled into an accurate state — the manifest answers version
//! questions only.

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
    /// Sort priority (smaller value first)
    pub fn rank(self) -> u8 {
        match self {
            Self::UpdateAvailable => 1,
            Self::UpToDate => 2,
            Self::NotChecked => 3,
            Self::Ignored => 9,
        }
    }
}

/// Effective repository for version lookup (manual-layer repo_url wins
/// over the automatic layer's inference; empty strings count as unset)
pub fn effective_repo<'a>(tool: &'a CliTool, user: Option<&'a CliUserEntry>) -> Option<&'a str> {
    user.and_then(|u| u.repo_url.as_deref())
        .or(tool.repository.as_deref())
        .filter(|s| !s.trim().is_empty())
}

/// Extract the manual layer's repo_url alone (the final override layer
/// of version_source; empty strings count as unset)
pub fn manual_repo(user: Option<&CliUserEntry>) -> Option<&str> {
    user.and_then(|u| u.repo_url.as_deref())
        .filter(|s| !s.trim().is_empty())
}

/// The query source for the latest version — **the single point where
/// install source and version source are decoupled**, priority
/// (high → low):
/// 1. **manual repo_url** (final override: a user-configured repository
///    is explicit intent);
/// 2. **package semantics → the install channel's registry** (the four
///    npm-family sources share the npm registry; brew formula/cask and
///    cargo likewise — follow the channel it was installed through);
/// 3. **list npm identity** (standalone-installed agents look up their
///    official npm package — the release pipeline goes through npm
///    first, registry metadata is the authoritative version source,
///    anonymously queryable and untouched by GitHub API rate limits);
/// 4. **automatic-layer repository** (the list's official repository /
///    curl|sh attribution forensics) → GitRepo fallback (rate-limit
///    sensitive: serves only tools where 3 and 4 both miss, e.g. go
///    install);
/// 5. none of the above → None ("not checked" would be a lie; no
///    status).
///
/// `manual_repo` takes only the **manual layer's** repo_url — the
/// automatic layer's repository lives on the tool and always ranks
/// after the registries (the old repo-first implementation once let
/// npm-installed codex/opencode be dragged to GitHub by list
/// repositories, turning the GitHub channel from edge case into the
/// mainstream; this reordering fixes that).
pub fn version_source(tool: &CliTool, manual_repo: Option<&str>) -> Option<VersionSource> {
    if let Some((host, repo)) = manual_repo.and_then(super::parse_repo_url) {
        return Some(VersionSource::GitRepo { host, repo });
    }
    // Registry channels need package semantics (standalone tools
    // without a package name have no registry to query)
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
            // Sources with a package name but no registry channel (pipx
            // etc.) keep falling through to the fallbacks
            _ => None,
        };
    }
    // Standalone list agents: official npm package identity (the
    // release pipeline goes through npm first)
    if super::agent::known_npm_package(&tool.name, None).is_some() {
        return Some(VersionSource::NpmRegistry);
    }
    // Automatic-layer repository fallback (list backfill /
    // install-script forensics)
    if let Some((host, repo)) = tool.repository.as_deref().and_then(super::parse_repo_url) {
        return Some(VersionSource::GitRepo { host, repo });
    }
    None
}

/// The query ident (registry package name / "owner/repo") — companion
/// parse at the same single point as [`version_source`]: GitRepo uses
/// the repository identity; registry sources use `package`, with the
/// list npm identity backfilling standalone agents without package
/// semantics (the server groups its queries by this instead of guessing
/// on its own).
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

/// Whether an update source is queryable (a registry or git repository).
/// Standalone/pipx/go/unknown sources default to none, but gain one
/// once a repository is configured or a list npm identity hits — version
/// tracking is decoupled from install source.
pub fn checkable(tool: &CliTool, manual_repo: Option<&str>) -> bool {
    version_source(tool, manual_repo).is_some()
}

/// Status determination merged with the manual layer; None = the tool
/// has no state worth stating (no update source and no custom check
/// configured, or local version unknown and uncomparable). The ignored
/// manual marking overrides everything.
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
        // Compared and equal → up to date
        (Some(_), Some(_)) => Some(CliStatus::UpToDate),
        // Only the latest version (found by a custom check, local
        // version unknown) → uncomparable, no status
        (None, Some(_)) => None,
        // Update source present but unchecked → not checked; no update
        // source → no state
        (_, None) if checkable(tool, manual_repo(user)) => Some(CliStatus::NotChecked),
        (_, None) => None,
    }
}

/// Lenient version comparison: split by `.`, within a segment compare
/// "leading numbers" numerically and the rest lexically; with equal
/// prefixes, fewer segments means smaller; a `-` suffix is a pre-release,
/// less than none. Not chasing full semver — good enough for
/// package-manager-world versions (2.101.0 / 0.153.4 / 1.2-beta.3).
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

/// A segment's leading number ("101" → 101; "2a" → 2; "beta" → None)
fn leading_number(s: &str) -> Option<u64> {
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

/// Snapshot ordering: pinned > status priority (stateless sink to the
/// bottom) > newest installs first (install-time descending) > name
/// lexicographic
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
        // Checked and equal → up to date (independent of install time)
        assert_eq!(compute(&t, None), Some(CliStatus::UpToDate));
        // Unchecked → not checked
        let mut t2 = tool(now);
        t2.latest = None;
        assert_eq!(compute(&t2, None), Some(CliStatus::NotChecked));
        // Local behind → update available
        let mut t3 = tool(now);
        t3.latest = Some("2.0.0".into());
        assert_eq!(compute(&t3, None), Some(CliStatus::UpdateAvailable));
        // Just-installed still speaks version only (time states
        // removed)
        let mut t4 = tool(now);
        t4.latest = None;
        t4.installed_at_ms = Some(now - 1000);
        assert_eq!(compute(&t4, None), Some(CliStatus::NotChecked));
        // No update source (standalone, no package name) → no state to
        // state
        let mut t5 = t2.clone();
        t5.source = CliSource::Standalone;
        t5.package = None;
        assert_eq!(compute(&t5, None), None);
        // The same standalone tool with a repository (the curl-installed
        // tapd-cli scenario) → version queryable
        let mut t7 = t5.clone();
        t7.repository = Some("https://cnb.cool/tapd.cn/skills/tapd-cli".into());
        assert_eq!(compute(&t7, None), Some(CliStatus::NotChecked));
        assert!(checkable(&t7, effective_repo(&t7, None)));
        // Manual-layer repository overrides the automatic layer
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
        // The four npm-family sources share the npm registry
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
                "{src:?} should query the npm registry"
            );
        }
        // Custom check found the latest but the local version is
        // unknown → uncomparable, no status
        let mut t6 = t5.clone();
        t6.version = None;
        t6.latest = Some("2.5.0".into());
        assert_eq!(compute(&t6, None), None);
        // Ignored overrides everything (even with an update available)
        let user = CliUserEntry {
            ignored: true,
            ..Default::default()
        };
        assert_eq!(compute(&t3, Some(&user)), Some(CliStatus::Ignored));
    }

    /// Query-source priority: manual repo > install-channel registry >
    /// list npm identity > automatic-repo fallback. The regression lock
    /// targets a real-machine incident: the old repo-first
    /// implementation let npm-installed codex/opencode be dragged to
    /// GitHub by list repositories, turning the GitHub channel from edge
    /// case into the mainstream (doubly exposed to rate limits and DNS
    /// pollution).
    #[test]
    fn version_source_priority_registry_over_auto_repo() {
        let now: u64 = 10_000_000_000_000;
        // ① npm-installed codex (repository backfilled by the list) →
        // registry beats the automatic repository
        let mut t = tool(now);
        t.name = "codex".into();
        t.package = Some("@openai/codex".into());
        t.repository = Some("https://github.com/openai/codex".into());
        let vs = version_source(&t, None).unwrap();
        assert_eq!(vs, VersionSource::NpmRegistry);
        assert_eq!(source_ident(&t, &vs).as_deref(), Some("@openai/codex"));

        // ② standalone codex (no package semantics; the list has both
        // the npm identity and the repository) → npm identity beats the
        // automatic repository, ident backfills the list package name
        let mut t2 = tool(now);
        t2.key = "bin:codex:/x/bin".into();
        t2.name = "codex".into();
        t2.source = CliSource::Standalone;
        t2.package = None;
        t2.repository = Some("https://github.com/openai/codex".into());
        let vs2 = version_source(&t2, None).unwrap();
        assert_eq!(vs2, VersionSource::NpmRegistry);
        assert_eq!(source_ident(&t2, &vs2).as_deref(), Some("@openai/codex"));

        // ③ standalone goose (no npm identity in the list, go install)
        // → automatic-repository fallback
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

        // ④ Neither npm identity nor repository (dsh: the npm
        // placeholder package is not admitted) → no update source
        let mut t4 = t3.clone();
        t4.name = "dsh".into();
        t4.repository = None;
        assert_eq!(version_source(&t4, None), None);

        // ⑤ Rename leftovers (@sourcegraph/amp) don't map to an npm
        // identity: a frozen old package would forever report "up to
        // date". Bare bin amp → the active package @ampcode/cli (the
        // post-rename owner); the old-package-name shape still queries
        // the installed package (honesty: compare against whatever
        // package is actually installed)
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

        // ⑥ brew cask claude-code (brew token, not a package name) →
        // the install channel's cask API first (follow the channel it
        // was installed through; no cross-channel npm query)
        let mut t6 = tool(now);
        t6.key = "brew:claude-code:claude".into();
        t6.name = "claude".into();
        t6.source = CliSource::Homebrew;
        t6.package = Some("claude-code".into());
        t6.cask = true;
        assert_eq!(version_source(&t6, None), Some(VersionSource::BrewCaskApi));

        // ⑦ Manual repo is final: beats the package-semantics registry
        let mut t7 = tool(now);
        t7.package = Some("a".into());
        assert_eq!(
            version_source(&t7, Some("github.com/o/r")),
            Some(VersionSource::GitRepo {
                host: GitHostKind::GitHub,
                repo: "o/r".into()
            })
        );

        // ⑧ standalone claude (curl|sh) → list npm identity (the bin
        // name maps to @anthropic-ai/claude-code — the claude-code
        // repository is private, the GitHub channel was hopeless
        // anyway, and npm is the only anonymously reachable
        // authoritative source)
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
            "stateless entries sink to the bottom"
        );
    }
}
