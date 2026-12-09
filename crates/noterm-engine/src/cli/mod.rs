//! CLI tool manifest domain: types, the state container, and events.
//!
//! Strictly separated from the project domain (`crate::types`): a CLI is
//! a "tool installed into the environment" with no launch-command /
//! access-entry semantics, never entering `ProjectConfig`/
//! `PersistedStore`. Data persists in two layers:
//! - `cli-cache.json`: scan facts (manifest/source/version/timestamps/
//!   automatic attribution), fully rebuildable;
//! - `cli-user.json`: the manual layer (notes/attribution corrections/
//!   ignore/pin), keyed by identity, never rebuilt.
//!
//! Hard rules:
//! - single authoritative state source: this module's snapshot is the one
//!   dataset for all three consumers (GUI/HTTP/MCP);
//! - network only at the edge: latest-version lookups are pulled by the
//!   server and "told" to this module via [`CliState::set_latest`]; the
//!   engine itself never sends requests;
//! - attribution confidence only goes up: Manual > Agent > Inferred >
//!   Unknown.

pub mod action;
pub mod agent;
pub mod agent_meta;
pub mod attribution;
pub mod dep_index;
pub mod scan;
pub mod status;
pub mod store;

pub use agent::{AgentConfidence, CliKind};
pub use attribution::Evidence;
pub use status::{CliStatus, compare_version};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// A tool's install source (scan attribution; serde snake_case, new
/// sources are additive)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliSource {
    Homebrew,
    Npm,
    /// pnpm global (`pnpm add -g`; pnpm v7+ lands in PNPM_HOME, bins are
    /// symlinks into the global/.pnpm virtual store)
    Pnpm,
    /// bun global (`bun add -g`; bins in ~/.bun/bin, packages in
    /// ~/.bun/install/global)
    Bun,
    Cargo,
    Pipx,
    Go,
    /// A package in the npx cache (~/.npm/_npx; not on PATH, version
    /// facts live in the cache's package.json)
    Npx,
    /// A standalone binary / dropped by an official install script,
    /// belonging to no known package manager
    Standalone,
    Unknown,
}

impl CliSource {
    /// Stable short name for identity keys and UI labels
    pub fn tag(self) -> &'static str {
        match self {
            Self::Homebrew => "brew",
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Bun => "bun",
            Self::Cargo => "cargo",
            Self::Pipx => "pipx",
            Self::Go => "go",
            Self::Npx => "npx",
            Self::Standalone => "bin",
            Self::Unknown => "unknown",
        }
    }
}

/// Git hosting platform (host dispatch for latest-version lookups;
/// `Git` = the fallback for any git host)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHostKind {
    GitHub,
    Cnb,
    /// Any git host: goes through the generic `git ls-remote --tags`
    /// fallback (works for any host)
    Git,
}

/// The query source for the latest version. **Install source and version
/// source are decoupled** (architecture decision): tapd-cli is installed
/// by a curl script (source=Standalone) but its latest version lives in
/// a CNB repository (version_source=GitRepo); npx-cached packages query
/// the npm registry; a repository address configured on the detail page
/// gives version tracking to tools that had no update source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum VersionSource {
    /// npm registry (applies to npm/pnpm/bun/npx — one registry)
    NpmRegistry,
    CratesIo,
    /// brew formula API (formulae.brew.sh/api/formula, versions.stable)
    BrewApi,
    /// brew cask API (formulae.brew.sh/api/cask, the version field) —
    /// both the query and the upgrade command (--cask) differ from
    /// formulas; identified by the Caskroom path during the scan
    BrewCaskApi,
    /// A git repository's releases/tags (the version channel for curl
    /// installs / go install)
    GitRepo {
        host: GitHostKind,
        repo: String,
    },
}

/// Parse a git repository from user input or an install-script URL.
/// Leniently accepts: a missing scheme (github.com/o/r), `.git` suffix,
/// SSH form (git@host:o/r), and truncation at known markers inside deep
/// paths (cnb's `/-/`, github's raw/releases/archive etc.). Returns None
/// when nothing parses (no host or no path) — never a hard guess.
pub fn parse_repo_url(input: &str) -> Option<(GitHostKind, String)> {
    let s = input.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    // SSH form: git@host:path
    let (host, rest) = if let Some(r) = s.strip_prefix("git@") {
        let (h, p) = r.split_once(':')?;
        (h.to_string(), p.to_string())
    } else {
        // URL form: strip the scheme (a bare host/path without a scheme is
        // also accepted)
        let no_scheme = s
            .strip_prefix("https://")
            .or_else(|| s.strip_prefix("http://"))
            .unwrap_or(s);
        let (h, p) = no_scheme.split_once('/')?;
        (h.to_string(), p.to_string())
    };
    if !host.contains('.') || rest.is_empty() {
        return None;
    }
    let repo = rest.trim_end_matches(".git");
    if repo.is_empty() {
        return None;
    }
    // Deep-path truncation: stop at known markers after the repository
    // path (cnb.cool/o/r/-/git/raw/…, github.com/o/r/releases/…)
    let mut segments: Vec<&str> = Vec::new();
    for seg in repo.split('/') {
        if seg == "-"
            || matches!(
                seg,
                "releases" | "raw" | "archive" | "tags" | "blob" | "tree"
            )
        {
            break;
        }
        segments.push(seg);
    }
    // raw.githubusercontent.com/o/r/<branch>/…: the repository is always
    // the first two segments
    if host == "raw.githubusercontent.com" {
        segments.truncate(2);
    }
    // The repository path needs at least two segments
    // (host/<owner>/<repo>); a last segment containing a dot looks like a
    // file (install.sh, tool.tar.gz) — a single-segment "repository" is
    // either a user page or a landing-page script, never recovered.
    // Note: only the last segment is checked — CNB organization names may
    // contain dots (tapd.cn/skills/tapd-cli)
    if segments.len() < 2 || segments.last().is_some_and(|s| s.contains('.')) {
        return None;
    }
    let kind = match host.as_str() {
        "github.com" | "raw.githubusercontent.com" | "www.github.com" => GitHostKind::GitHub,
        "cnb.cool" | "www.cnb.cool" | "api.cnb.cool" => GitHostKind::Cnb,
        _ => GitHostKind::Git,
    };
    // For generic hosts the repo field stores the full URL (ls-remote
    // needs it; GitHub/Cnb store owner/path for API assembly) — the two
    // shapes are distinguished by host kind, consumers dispatch on it
    let repo = match kind {
        GitHostKind::Git => format!("https://{host}/{}", segments.join("/")),
        _ => segments.join("/"),
    };
    Some((kind, repo))
}

/// Install attribution (automatic-layer result; manual corrections live
/// in [`CliUserEntry::attribution`], overriding at snapshot time)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    pub kind: AttributionKind,
    /// Agent name given by an Agent report or a manual correction
    /// (e.g. "Claude Code")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Evidence description ("brew install gh · timing match" / "npm log:
    /// non-interactive install"), carried only at the inferred level —
    /// the copy layer never dresses inference up as fact
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
}

impl Attribution {
    pub fn unknown() -> Self {
        Self {
            kind: AttributionKind::Unknown,
            agent: None,
            evidence: None,
            at_ms: None,
        }
    }

    /// Confidence order: the larger the value, the more trusted. Merging
    /// only moves upward.
    pub(crate) fn rank(&self) -> u8 {
        match self.kind {
            AttributionKind::Manual | AttributionKind::ManualAi => 4,
            AttributionKind::Agent => 3,
            AttributionKind::Inferred => 2,
            AttributionKind::Unknown => 1,
        }
    }
}

impl Default for Attribution {
    fn default() -> Self {
        Self::unknown()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionKind {
    /// Manually corrected to "I installed it" (final; no automatic source
    /// rewrites it)
    Manual,
    /// Manually corrected to "AI installed it" (final). Independent of
    /// Manual: the Agent name is optional — "installed by AI, unsure
    /// which" must be expressible without a name, without falling back
    /// to "I installed it"
    ManualAi,
    /// Reported by an Agent via MCP
    Agent,
    /// Inferred post-hoc from history / npm logs
    Inferred,
    Unknown,
}

/// Manually corrected attribution value (persisted in cli-user.json)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualAttribution {
    Mine,
    Ai {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
}

/// Per-version release records from a registry (the `time` object of an
/// npm registry doc / the `versions` array of crates.io; brew and git
/// sources have no per-version times and produce nothing — install time
/// is never passed off as release time). Written into tool entries by
/// the server via [`CliState::set_meta`] after its query
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionPoint {
    pub version: String,
    /// Release time (ISO 8601 string kept verbatim; relative times are
    /// computed by the frontend)
    pub iso_time: String,
}

/// Tool-side entry of the Tools×Projects dependency index (an element of
/// [`CliTool::used_by`]): **the id is the jump key** (the project
/// config's stable identity — renames and name collisions never break
/// it), name is display-only. serde untagged keeps old archives
/// compatible: cli-cache.json files predating the id-based repair store
/// a plain array of name strings — loaded as [`UsedByProject::Name`]
/// (id unknown, jumps fall back to resolving by name), re-mounted as the
/// real [`UsedByProject::Project`] on the next scan
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UsedByProject {
    /// Current shape: stable project id + display name (dep_index's
    /// mounted product)
    Project { id: String, name: String },
    /// Legacy-archive shape: project name only (load-compat only, never
    /// produced by new code)
    Name(String),
}

impl UsedByProject {
    /// Display name (copy on the cross-domain jump row; the jump key is
    /// the id, see [`UsedByProject`])
    pub fn name(&self) -> &str {
        match self {
            Self::Project { name, .. } => name,
            Self::Name(name) => name,
        }
    }
}

/// Scan facts (an entry of cli-cache.json; all regenerable — delete the
/// archive and rescan to restore)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliTool {
    /// Identity key: `{source}:{package or canonical name}:{bin name}` —
    /// not an absolute path, so an nvm version switch never orphans it
    pub key: String,
    pub name: String,
    pub path: String,
    pub source: CliSource,
    /// Package name in the package manager (scoped packages differ from
    /// the bin name: claude ← @anthropic-ai/claude-code)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Other command names the same package provides (on PATH; the main
    /// command is [`CliTool::name`], not listed here). One formula/
    /// package often carries multiple bins (ffmpeg → ffmpeg/ffprobe/…);
    /// enumerating per-bin would flood the manifest (136 entries on a
    /// real machine, dozens from ffmpeg alone) — aggregated per package
    /// and attached here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bins: Option<Vec<String>>,
    /// Local version: package-manager metadata first (brew linkage /
    /// npm manifest / cargo list), `--version` probing when metadata is
    /// absent (see the scan.rs header); absent = version unknown
    pub version: Option<String>,
    /// Registry latest version (written after the server's query; None =
    /// not checked)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// Time of the last latest-version check (throttling basis: batch
    /// checks triggered by HTTP/agent are skipped within the TTL; manual
    /// GUI checks are unrestricted). Lives and dies with latest — a
    /// rescan that keeps latest keeps it too
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at_ms: Option<u64>,
    /// Source repository inferred by attribution (the URL in a curl|sh
    /// install command; automatic-layer evidence, overridable by the
    /// manual layer's repo_url). With it, standalone-installed tools can
    /// also query GitHost latest versions
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// Raw install command captured by attribution (curl … | sh): the
    /// "copy-style upgrade" suggestion for repository-installed tools
    /// (rerun the install script to upgrade; the GUI never runs remote
    /// scripts on the user's behalf — a security boundary)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_cmd: Option<String>,
    /// APFS birthtime (the best approximation of install time)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at_ms: Option<u64>,
    /// Homebrew cask (identified via Caskroom symlinks): version queries
    /// go to the cask API, upgrade/uninstall commands carry `--cask`.
    /// Casks don't join the formula dependency tree (never pulled in as
    /// a dependency), so the scan admits them all with no receipt
    /// filtering
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cask: bool,
    /// Agent-identification confidence (produced by the scan pipeline:
    /// only the built-in list Known; the manual layer's kind overrides
    /// finally to Manual / None at snapshot merge). None = not an Agent.
    /// The identifier lives in the `agent` module (pure functions, scan
    /// only; dependency sniffing has been deleted)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_confidence: Option<AgentConfidence>,
    /// File size of standalone-installed tools (no package-manager
    /// metadata) (bytes; picked up by discover's fs metadata in passing)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<u64>,
    /// Code signature of standalone-installed tools (`codesign -dv`
    /// query; None = undeterminable/unprobed, not rendered). Some(true)
    /// = signed with a certificate chain; Some(false) = unsigned/ad-hoc
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_signed: Option<bool>,
    /// Agent login state (home-directory config probing in `agent_meta`):
    /// Some(true/false) = probed (logged in / logged out); None =
    /// unadapted or config files missing (credentials may live in the
    /// Keychain etc. — the unknown stays dignified, no guessing).
    /// **Overwritten directly on every scan round** (login states rotate;
    /// the opposite of code_signed's keep-old semantics)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_state: Option<bool>,
    /// MCP server names mounted by the Agent (key names of the config
    /// file's mcpServers/mcp_servers): Some(vec![]) = config read but
    /// nothing mounted (honest empty state); None = unadapted or no
    /// config file. A list containing "noterm" = the Agent is connected
    /// to NoTerm (the bootstrap channel, our own MCP server — an
    /// authoritative data point; the frontend shows a badge on it)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<String>>,
    /// Registry description (written via [`CliState::set_meta`] after the
    /// server's query; None = not found, untouched by the scan — network
    /// only at the edge)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Registry license (same as description)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Registry version history (written via [`CliState::set_meta`] after
    /// the server's query, **overwritten at check time** — same batch and
    /// TTL as latest: query failures keep the old value by absence, 404
    /// and "source has no per-version times" both map to None. Not
    /// produced by the scan (apply_scan keeps the old value, same as
    /// description). Always None for brew / git sources — the frontend
    /// renders no section (honest degradation)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_history: Option<Vec<VersionPoint>>,
    /// Registered projects using this tool as a dependency (the
    /// Tools×Projects dependency index, see dep_index.rs): recomputed by
    /// the engine each scan round, mounted onto fresh before apply_scan,
    /// **overwriting wholesale** (same non-keeping semantics as
    /// agent_meta — project add/remove/edit waits for the next scan, no
    /// real-time in MVP). None = no registered project uses it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<Vec<UsedByProject>>,
    /// Roster-agent missing state: home-directory config evidence is
    /// present (the adapter can read the config files) but the binary is
    /// gone — the CLI vanished while the config remains; the entry stays
    /// in the manifest with this flag. true = missing state (no Update/
    /// Uninstall actions offered); when the binary reappears the fresh
    /// entry overwrites normally and the flag clears itself. The scan
    /// pipeline always produces false (the field is written only in
    /// apply_scan's missing branch); serde default keeps old archives
    /// compatible
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cli_missing: bool,
    #[serde(default)]
    pub attribution: Attribution,
}

/// Manual-layer entry (cli-user.json; only "humans" can write it — no
/// HTTP/MCP write entry)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliUserEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<ManualAttribution>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Custom check command (e.g. `tapd-cli self check`): the
    /// version-comparison channel for tools without an update source;
    /// the version number parsed from its output goes into latest and
    /// drives the status machine
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_cmd: Option<String>,
    /// Custom upgrade command (e.g. `tapd-cli self update`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_cmd: Option<String>,
    /// Human-confirmed version-source repository (github.com/o/r /
    /// cnb.cool/o/r etc., scheme optional): overrides the automatic
    /// layer's inference, hooking standalone-installed tools into GitHost
    /// version tracking
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    /// Manual-layer entry kind (Agent identification fallback): None =
    /// follow automatic detection (the scan pipeline's built-in list);
    /// Some is final, overriding agent_confidence at snapshot merge and
    /// never rewritten by scans (aligned with attribution Manual's
    /// only-up semantics)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CliKind>,
}

/// Manual-layer write patch (arrives via a Tauri command; None = don't
/// touch that field). Protocol note (the serde double-option trap): over
/// IPC, `{"note": null}` deserializes to the outer None (= don't touch);
/// `Some(None)` is simply not expressible in JSON — so "clear" uses
/// explicit semantics: an empty note string = clear; attribution
/// clearing goes through the separate `clear_attribution`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliUserPatch {
    /// Some(empty string) = clear the note; Some(non-empty) = set it
    pub note: Option<String>,
    /// Some(m) = set manual attribution (clearing goes through
    /// clear_attribution)
    pub attribution: Option<ManualAttribution>,
    /// Some(true) = clear manual attribution (fall back to the automatic
    /// layer)
    pub clear_attribution: Option<bool>,
    /// Custom check/upgrade commands; empty string = clear
    pub check_cmd: Option<String>,
    pub update_cmd: Option<String>,
    /// Version-source repository; empty string = clear (fall back to the
    /// automatic layer's inference)
    pub repo_url: Option<String>,
    /// Manual Agent marking (agent = is an Agent / tool = ordinary tool;
    /// clearing goes through clear_kind)
    pub kind: Option<CliKind>,
    /// Some(true) = clear the manual Agent marking (fall back to
    /// automatic detection)
    pub clear_kind: Option<bool>,
    pub ignored: Option<bool>,
    pub pinned: Option<bool>,
}

/// Snapshot entry: scan facts + manual-layer merge (note/pinned/manual
/// attribution) + status computation. Consumers use it as-is — no
/// recomputing status, no manual-layer lookups.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CliEntry {
    pub tool: CliTool,
    /// Status exists only for tools with an update source; after
    /// decoupling version source from install source, standalone tools
    /// with a configured repository are also queryable (GitHost). None =
    /// no badge shown
    pub status: Option<CliStatus>,
    /// Whether an update source is queryable (a registry or git
    /// repository; engine single-point verdict — the frontend shows/hides
    /// check controls and custom-command config rows based on it)
    pub checkable: bool,
    /// The effective version-query source (parsed at the engine's single
    /// point, priority per `status::version_source`: manual repo >
    /// install-channel registry > list npm identity > automatic-repo
    /// fallback). The server groups its queries by this — no more
    /// guessing from CliSource on its own; the GUI can ignore it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_source: Option<VersionSource>,
    /// The ident for that query source (registry package name /
    /// "owner/repo"; with NpmRegistry it is the package, standalone
    /// Agents backfill the list npm identity). Parsed in the same batch
    /// as version_source; the server's grouping key
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ident: Option<String>,
    /// Effective version-source repository (manual-layer repo_url >
    /// automatic-layer repository; None = undetermined)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    /// Manual-layer note (None = not written)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Manual-layer pin
    pub pinned: bool,
    /// Manual-layer custom commands (None = not configured)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_cmd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_cmd: Option<String>,
    /// Manual-layer Agent marking (None = automatic detection; when Some,
    /// agent_confidence is the final value)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<CliKind>,
}

/// Registry metadata returned by the server (the write payload of
/// `Engine::set_cli_meta`, per-key). latest's three-state semantics
/// match [`CliState::set_latest`]: `Some(v)` = found; `None` =
/// confirmed absent (an explicit negative like 404, overwriting to "not
/// checked"). description / license None = not obtained this round
/// (failure/missing field) — **keep the old value**; a known description
/// is never wiped by an empty one. history is **overwritten** in the
/// same batch as latest: written when found, None on 404 (version
/// history is a query product, not an independent fact — it follows
/// latest's source of truth).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliRegistryMeta {
    pub latest: Option<String>,
    pub description: Option<String>,
    pub license: Option<String>,
    pub history: Option<Vec<VersionPoint>>,
}

/// Project-side view of the Tools×Projects dependency index (carried by
/// the snapshot; the data source of the frontend's project-detail
/// "local tools" section). Recomputed each scan round (dep_index.rs);
/// updates after project add/remove/edit wait for the next scan — no
/// real-time in MVP
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectLocalTools {
    pub project_id: String,
    pub project_name: String,
    /// Tools from this project's dependencies that hit the global
    /// manifest: (identity key, display name), name-ordered
    pub tools: Vec<(String, String)>,
}

/// Full snapshot (the manifest domain is small — pulling it whole after
/// an event suffices; no incremental protocol)
#[derive(Debug, Clone, Serialize)]
pub struct CliSnapshot {
    pub tools: Vec<CliEntry>,
    pub seq: u64,
    /// Whether a scan is in progress (the UI's loading state: empty
    /// manifest + scanning ≠ empty result)
    pub scanning: bool,
    /// In-flight actions (key → action; basis for the UI's local spinner
    /// and disabled state)
    pub running_actions: HashMap<String, action::CliAction>,
    /// Project-side view of the Tools×Projects dependency index
    /// (recomputed each scan round; see ProjectLocalTools)
    pub project_tools: Vec<ProjectLocalTools>,
}

/// Manifest-change event: the payload is just a seq; consumers pull the
/// full snapshot on receipt
#[derive(Debug, Clone, Copy, Serialize)]
pub struct CliEvent {
    pub seq: u64,
}

/// CLI-domain state container (held composed by the Engine; thread-safe
/// on its own)
/// Output archive of a tool's most recent action (persisted to
/// cli-action-logs.json at terminal-state moments, reviewable after
/// restart — the in-memory archive dies with the process, and debugging
/// an opencode issue with no record to look at was the direct lesson;
/// text is capped by ACTION_LOG_CAP, so size is bounded)
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CliActionLog {
    /// Action kind: check / update / uninstall
    pub kind: String,
    /// Still executing (basis for the frontend tail's active state)
    pub running: bool,
    /// Outcome (None = in progress; Some(true/false) = success/failure —
    /// the failure card stays, the success card folds on end, the badge
    /// slot takes over presenting the result)
    pub ok: Option<bool>,
    /// Merged output text (stdout+stderr feed order; keeps the tail past
    /// the cap)
    pub text: String,
    pub updated_at_ms: u64,
}

/// Action-output event (broadcast chunk by chunk; the frontend's live
/// tail)
#[derive(Debug, Clone, serde::Serialize)]
pub struct CliActionLogEvent {
    pub key: String,
    /// Same source as CliActionLog.kind
    pub kind: String,
    /// The text appended in this batch (line boundaries not guaranteed)
    pub text: String,
    /// true = action in progress (begin events have empty text,
    /// running=true)
    pub running: bool,
    /// Outcome (carried only by end events)
    pub ok: Option<bool>,
}

/// Archive text cap (keeps the tail): package-manager output rarely
/// exceeds a few KB; 32KB leaves ample headroom for long brew logs
const ACTION_LOG_CAP: usize = 32 * 1024;

pub struct CliState {
    tools: StdMutex<HashMap<String, CliTool>>,
    user: StdMutex<HashMap<String, CliUserEntry>>,
    tx: broadcast::Sender<CliEvent>,
    /// Action-output broadcast (independent of the manifest-event channel
    /// — output chunks shouldn't trigger a full snapshot re-pull on the
    /// frontend)
    log_tx: broadcast::Sender<CliActionLogEvent>,
    /// Output archive of each tool's most recent action (pulled to fill
    /// in on a cold-opened detail page)
    last_logs: StdMutex<HashMap<String, CliActionLog>>,
    seq: AtomicU64,
    scanning: AtomicBool,
    /// Flag for scan requests turned away by re-entry guarding: the
    /// current scan's owner runs one more round after it finishes (the
    /// codex incident: a post-action rescan hitting an in-flight scan
    /// was silently swallowed by the CAS, and entries lost in the
    /// half-updated window never healed — see run_cli_scan)
    scan_redrive: AtomicBool,
    /// Project-side view of the Tools×Projects dependency index
    /// (recomputed per scan round; derived data, not persisted)
    project_tools: StdMutex<Vec<ProjectLocalTools>>,
    /// In-flight actions (update/uninstall; basis for the UI's local
    /// spinner)
    pub(crate) active_actions: action::ActiveActions,
    /// Same-origin serial queues: one permit=1 queue each for the
    /// npm family / brew / cargo, holding the slot for the whole
    /// action-execution lifecycle (family partitioning semantics in
    /// action::ActionLane)
    pub(crate) action_lanes: action::ActionLanes,
    cache_path: Option<PathBuf>,
    user_path: Option<PathBuf>,
    persist_lock: StdMutex<()>,
}

/// Whether the exact (name, package) is already covered by fresh (the
/// adoption verdict for stubs with package names)
fn fresh_ids_explicit(
    merged: &HashMap<String, CliTool>,
    name: &str,
    package: &Option<String>,
) -> bool {
    merged
        .values()
        .any(|t| t.name == name && t.package == *package)
}

/// With NOTERM_SEED_DEMO on, demo entries survive scans (with it off,
/// the real scan clears the fake data — demo tools must not be baked
/// into the real cache)
fn keeps_demo_entries() -> bool {
    std::env::var("NOTERM_SEED_DEMO").is_ok()
}

impl CliState {
    pub fn new(cache_path: Option<PathBuf>, user_path: Option<PathBuf>) -> Self {
        let s = Self {
            tools: StdMutex::new(HashMap::new()),
            user: StdMutex::new(HashMap::new()),
            tx: broadcast::channel(64).0,
            log_tx: broadcast::channel(256).0,
            last_logs: StdMutex::new(HashMap::new()),
            seq: AtomicU64::new(0),
            scanning: AtomicBool::new(false),
            scan_redrive: AtomicBool::new(false),
            project_tools: StdMutex::new(Vec::new()),
            active_actions: action::ActiveActions::default(),
            action_lanes: action::ActionLanes::default(),
            cache_path,
            user_path,
            persist_lock: StdMutex::new(()),
        };
        s.load_from_disk();
        s
    }

    /// Load both persistence layers. Corrupt archives (unreadable/
    /// unparseable/unknown version) are quarantined first to preserve
    /// the scene, then degraded to empty: cache is rebuildable, but user
    /// is the "never rebuilt" manual layer — starting with an empty table
    /// would overwrite the corrupt archive on the next persist, i.e.
    /// permanent loss.
    fn load_from_disk(&self) {
        if let Some(p) = &self.user_path {
            match Self::parse_store::<store::CliUserFile>(p) {
                Ok(Some(file)) => {
                    *self.user.lock().unwrap_or_else(|e| e.into_inner()) = file.entries;
                }
                Ok(None) => {}
                Err(()) => store::quarantine(p),
            }
        }
        if let Some(p) = &self.cache_path {
            match Self::parse_store::<store::CliCacheFile>(p) {
                Ok(Some(file)) => {
                    *self.tools.lock().unwrap_or_else(|e| e.into_inner()) =
                        file.tools.into_iter().map(|t| (t.key.clone(), t)).collect();
                }
                Ok(None) => {}
                Err(()) => store::quarantine(p),
            }
        }
        // Action archive (cli-action-logs.json, derived into the same
        // directory as cache): on cold open, review the last session's
        // terminal action states (the in-memory archive is cleared at
        // begin; history lives only here)
        if let Some(p) = self.action_logs_path() {
            match Self::parse_store::<store::CliActionLogsFile>(&p) {
                Ok(Some(file)) => {
                    *self.last_logs.lock().unwrap_or_else(|e| e.into_inner()) = file.logs;
                }
                Ok(None) => {}
                Err(()) => store::quarantine(&p),
            }
        }
    }

    /// Parse one archive: Ok(None) = file doesn't exist (first run, no
    /// quarantine needed); Err = file present but unreadable/unparseable,
    /// or an unknown version. The version gate runs before structural
    /// deserialization — silently mixed-reading an unknown version whose
    /// fields happen to be compatible only yields unannounced semantic
    /// drift; a future v2 hooks its migration here (compatible read or
    /// quarantine-and-degrade).
    fn parse_store<T: serde::de::DeserializeOwned>(
        path: &std::path::Path,
    ) -> Result<Option<T>, ()> {
        let json = match std::fs::read_to_string(path) {
            Ok(j) => j,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        };
        let value: serde_json::Value = serde_json::from_str(&json).map_err(|_| ())?;
        if value.get("version").and_then(|v| v.as_u64()) != Some(store::FILE_VERSION as u64) {
            return Err(());
        }
        serde_json::from_value(value).map(Some).map_err(|_| ())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CliEvent> {
        self.tx.subscribe()
    }

    /// Live subscription to action output (the shell layer forwards it
    /// as the cli-action-log global event)
    pub fn subscribe_logs(&self) -> broadcast::Receiver<CliActionLogEvent> {
        self.log_tx.subscribe()
    }

    /// Output archive of a tool's most recent action (None = the tool has
    /// had no action yet)
    pub fn action_log(&self, key: &str) -> Option<CliActionLog> {
        self.last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    /// Action start: clear the old archive and broadcast begin (the
    /// frontend resets its local tail on this)
    pub(crate) fn begin_action_log(&self, key: &str, kind: &str) {
        let now = crate::types::now_ms();
        self.last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                key.to_string(),
                CliActionLog {
                    kind: kind.to_string(),
                    running: true,
                    ok: None,
                    text: String::new(),
                    updated_at_ms: now,
                },
            );
        let _ = self.log_tx.send(CliActionLogEvent {
            key: key.to_string(),
            kind: kind.to_string(),
            text: String::new(),
            running: true,
            ok: None,
        });
    }

    /// Append one output chunk (archive keeps the tail + broadcast the
    /// full chunk — lagging subscribers that missed chunks can recover
    /// from the archive)
    pub(crate) fn append_action_log(&self, key: &str, text: &str) {
        let mut logs = self.last_logs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(log) = logs.get_mut(key) else { return };
        log.text.push_str(text);
        let overflow = log.text.len().saturating_sub(ACTION_LOG_CAP);
        if overflow > 0 {
            log.text.drain(..overflow);
        }
        log.updated_at_ms = crate::types::now_ms();
        let event = CliActionLogEvent {
            key: key.to_string(),
            kind: log.kind.clone(),
            text: text.to_string(),
            running: true,
            ok: None,
        };
        drop(logs);
        let _ = self.log_tx.send(event);
    }

    /// Action end: set running=false + the outcome (failure card stays,
    /// success card folds on the frontend); persisted at the
    /// terminal-state moment (cli-action-logs.json) — still reviewable
    /// from the detail page / for debugging after a restart
    pub(crate) fn end_action_log(&self, key: &str, ok: bool) {
        let mut logs = self.last_logs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(log) = logs.get_mut(key) else { return };
        log.running = false;
        log.ok = Some(ok);
        log.updated_at_ms = crate::types::now_ms();
        let event = CliActionLogEvent {
            key: key.to_string(),
            kind: log.kind.clone(),
            text: String::new(),
            running: false,
            ok: Some(ok),
        };
        drop(logs);
        self.persist_action_logs();
        let _ = self.log_tx.send(event);
    }

    /// Action-archive file path (derived into the same directory as
    /// cli-cache.json — the archive follows the cache; when cache is
    /// absent (pure in-memory mode, e.g. tests) nothing is persisted)
    fn action_logs_path(&self) -> Option<std::path::PathBuf> {
        self.cache_path
            .as_ref()
            .map(|p| p.with_file_name("cli-action-logs.json"))
    }

    /// Persist the archive at terminal states: whole-table write (entry
    /// text already capped by ACTION_LOG_CAP, so size is bounded; stale
    /// keys of vanished tools are naturally evicted by the next
    /// whole-table write from any action)
    fn persist_action_logs(&self) {
        let Some(path) = self.action_logs_path() else {
            return;
        };
        let logs = self
            .last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let file = store::CliActionLogsFile {
            version: store::FILE_VERSION,
            logs,
        };
        let _guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store::write_json_atomic(&path, &file);
    }

    /// Read a manual-layer custom command (None = not configured)
    pub fn user_command_for(&self, key: &str, check: bool) -> Option<String> {
        let user = self.user.lock().unwrap_or_else(|e| e.into_inner());
        let entry = user.get(key)?;
        if check {
            entry.check_cmd.clone()
        } else {
            entry.update_cmd.clone()
        }
    }

    /// Read-only snapshot of the tool table (for action executors
    /// looking up tools)
    pub(crate) fn tools_snapshot(&self) -> HashMap<String, CliTool> {
        self.tools.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Broadcast one manifest change (lets the UI re-pull spinner state
    /// at action start/end)
    pub(crate) fn bump_event(&self) {
        self.bump();
    }

    fn bump(&self) -> u64 {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.tx.send(CliEvent { seq });
        seq
    }

    /// Merged snapshot: machine facts + manual layer (manual attribution
    /// as the final override) + status + ordering
    pub fn snapshot(&self) -> CliSnapshot {
        let tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        let user = self.user.lock().unwrap_or_else(|e| e.into_inner());

        let mut entries: Vec<CliEntry> = tools
            .values()
            .map(|t| {
                let mut merged = t.clone();
                let user = user.get(&t.key);
                if let Some(u) = user
                    && let Some(m) = &u.attribution
                {
                    merged.attribution = manual_to_attribution(m);
                }
                // The manual final layer of Agent identification:
                // kind=agent → Manual; kind=tool → a veto (None); None =
                // keep the scan pipeline's automatic verdict
                let kind = user.and_then(|u| u.kind);
                if let Some(k) = kind {
                    merged.agent_confidence = match k {
                        CliKind::Agent => Some(AgentConfidence::Manual),
                        CliKind::Tool => None,
                    };
                }
                let status = status::compute(&merged, user);
                // Single-point parsing of the version-query source (the
                // server consumes it directly for grouped checks instead
                // of guessing)
                let manual = status::manual_repo(user);
                let version_source = status::version_source(&merged, manual);
                let checkable = version_source.is_some();
                let source_ident = version_source
                    .as_ref()
                    .and_then(|t| status::source_ident(&merged, t));
                let repo_url = user
                    .and_then(|u| u.repo_url.clone())
                    .or_else(|| merged.repository.clone());
                CliEntry {
                    tool: merged,
                    status,
                    checkable,
                    version_source,
                    source_ident,
                    repo_url,
                    note: user.and_then(|u| u.note.clone()),
                    pinned: user.is_some_and(|u| u.pinned),
                    check_cmd: user.and_then(|u| u.check_cmd.clone()),
                    update_cmd: user.and_then(|u| u.update_cmd.clone()),
                    kind,
                }
            })
            .collect();
        status::sort_entries(&mut entries);
        CliSnapshot {
            tools: entries,
            seq: self.seq.load(Ordering::SeqCst),
            scanning: self.scanning.load(Ordering::SeqCst),
            running_actions: self.active_actions.snapshot(),
            project_tools: self
                .project_tools
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }

    /// Write of the project-side Tools×Projects view (called each round
    /// by run_cli_scan; derived data, not persisted). Broadcasts only on
    /// value change — the same round's apply_scan usually bumps too;
    /// this fires only for "manifest unchanged but project index
    /// changed" (e.g. a newly registered project with dependencies)
    pub fn set_project_tools(&self, project_tools: Vec<ProjectLocalTools>) {
        let mut slot = self.project_tools.lock().unwrap_or_else(|e| e.into_inner());
        if *slot == project_tools {
            return;
        }
        *slot = project_tools;
        drop(slot);
        self.bump();
    }

    /// Manual-layer write (GUI-only; no HTTP/MCP entry); true = the tool
    /// was found. Lock-order hard rule: **tools → user** throughout (the
    /// reverse order once caused an AB-BA deadlock — a GUI note write
    /// and an HTTP manifest read running concurrently hung both
    /// permanently)
    pub fn set_user(&self, key: &str, patch: CliUserPatch) -> bool {
        // The automatic layer's inferred repository must be captured
        // first: effective binding = manual-layer repo_url >
        // automatic-layer repository (same formula as the snapshot
        // merge); the "did the binding change" comparison below needs it
        // to handle unbinding (clearing the manual layer falls back to
        // the automatic layer)
        let auto_repo = {
            let tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            if !tools.contains_key(key) && patch != CliUserPatch::default() {
                return false;
            }
            tools.get(key).and_then(|t| t.repository.clone())
        };
        let mut user = self.user.lock().unwrap_or_else(|e| e.into_inner());
        let entry = user.entry(key.to_string()).or_default();
        // Archive before applying the patch: the old manual-layer binding
        // (input of the effective-binding comparison) + whether this
        // touch affected repo_url (the loop below moves fields out of
        // patch)
        let old_user_repo = entry.repo_url.clone();
        let repo_touched = patch.repo_url.is_some();
        if let Some(note) = patch.note {
            entry.note = if note.trim().is_empty() {
                None
            } else {
                Some(note)
            };
        }
        if let Some(attr) = patch.attribution {
            entry.attribution = Some(attr);
        }
        if patch.clear_attribution == Some(true) {
            entry.attribution = None;
        }
        if let Some(kind) = patch.kind {
            entry.kind = Some(kind);
        }
        if patch.clear_kind == Some(true) {
            entry.kind = None;
        }
        for (field, value) in [
            (&mut entry.check_cmd, patch.check_cmd),
            (&mut entry.update_cmd, patch.update_cmd),
            (&mut entry.repo_url, patch.repo_url),
        ] {
            if let Some(v) = value {
                *field = if v.trim().is_empty() { None } else { Some(v) };
            }
        }
        if let Some(ignored) = patch.ignored {
            entry.ignored = ignored;
        }
        if let Some(pinned) = patch.pinned {
            entry.pinned = pinned;
        }
        // Honest binding semantics: when the effective version source
        // changes (rebinding to a new repository, or unbinding — clearing
        // the manual layer falls back to the automatic layer / no
        // source), the old latest was a conclusion queried against a
        // different repository and is voided with it: clear latest and
        // checked_at (back to "not checked"), refilled by the next check
        // / the verification check after saving. Saving the same value
        // (form persisted verbatim) doesn't trigger this — conclusions
        // already queried must not be wiped repeatedly. Unbinding clears
        // too: with no queryable source, a leftover latest only shows a
        // stale comparison.
        let binding_changed = repo_touched
            && ({
                let effective =
                    |manual: &Option<String>| manual.clone().or_else(|| auto_repo.clone());
                effective(&entry.repo_url) != effective(&old_user_repo)
            });
        drop(user);
        if binding_changed {
            // Keep the lock order one-way: user is released before taking
            // tools (never hold the reverse order simultaneously)
            let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(t) = tools.get_mut(key) {
                t.latest = None;
                t.checked_at_ms = None;
            }
            drop(tools);
        }
        self.persist_user();
        self.bump();
        true
    }

    /// The "tell" entry after the server queries the registry's latest:
    /// updates only latest and the check timestamp, touching no other
    /// facts. `latest` is keyed by identity key; keys not found are not
    /// written (old value kept); a None value = marked not checked.
    pub fn set_latest(&self, latest: HashMap<String, Option<String>>) {
        let now = crate::types::now_ms();
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        for (key, value) in latest {
            if let Some(t) = tools.get_mut(&key) {
                t.latest = value;
                t.checked_at_ms = Some(now);
            }
        }
        drop(tools);
        self.persist_cache();
        self.bump();
    }

    /// The "tell" entry after the server queries registry **metadata**
    /// (version + description/license + version history): latest
    /// semantics match [`Self::set_latest`] (None = confirmed absent,
    /// checked_at still refreshed); description/license absent (None)
    /// keep the old value — failure/missing field never clears a known
    /// description, the same spirit as latest's "query failure keeps the
    /// old value"; history is **overwritten** in the same batch as
    /// latest (version history follows this query's source of truth, no
    /// stitching across check cycles). The engine itself sends no
    /// network requests.
    pub fn set_meta(&self, meta: HashMap<String, CliRegistryMeta>) {
        if meta.is_empty() {
            return;
        }
        let now = crate::types::now_ms();
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        for (key, m) in meta {
            if let Some(t) = tools.get_mut(&key) {
                t.latest = m.latest;
                t.checked_at_ms = Some(now);
                if m.description.is_some() {
                    t.description = m.description;
                }
                if m.license.is_some() {
                    t.license = m.license;
                }
                // Version history overwritten in the same batch (same
                // source of truth as latest)
                t.version_history = m.history;
            }
        }
        drop(tools);
        self.persist_cache();
        self.bump();
    }

    /// Immediate version backfill after an upgrade action: writes only
    /// version (from probing), leaving other facts untouched. No
    /// broadcast when the value is unchanged — apply_scan doesn't bump
    /// on a changeless rescan either, and extra events only make the UI
    /// refresh for nothing. Probe failures are the caller's business,
    /// not handled here.
    pub fn set_version(&self, key: &str, version: String) {
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = tools.get_mut(key) else {
            return;
        };
        if t.version.as_deref() == Some(version.as_str()) {
            return;
        }
        t.version = Some(version);
        drop(tools);
        self.persist_cache();
        self.bump();
    }

    /// Manifest removal after a successful delete action: immediately
    /// drop the entry + clear its action-output archive + broadcast; the
    /// caller then runs a full rescan to finish. **The manual-layer
    /// entry is kept** — aligned with uninstall semantics (the user's
    /// note/custom commands/attribution survive a reinstall; vanishing
    /// on uninstall goes through apply_scan's orphan-adoption path, user
    /// is untouched here). Lock order: tools → last_logs (same direction
    /// as apply_scan / purge_demo_entries).
    pub fn remove_tool(&self, key: &str) -> bool {
        let removed = {
            let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            tools.remove(key).is_some()
        };
        if removed {
            // The vanished tool's action-output archive is cleared too
            // (an in-memory record shouldn't outlive the tool)
            self.last_logs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(key);
            self.persist_cache();
            self.bump();
        }
        removed
    }

    /// Cache write of the help-output parse result (called after the
    /// detail page pulls it on demand). Some(vec) persists — including
    /// an empty vec (pulled but nothing parseable, no retry); no
    /// broadcast when the value is unchanged.
    /// Agent install report (MCP → HTTP → here): claim a tool by bin
    /// name or package name; when unclaimable, record a
    /// pending-claim stub (adopted by the next scan); attribution merges
    /// by evidence, only going up.
    pub fn report_install(
        &self,
        name: &str,
        package: Option<&str>,
        version: Option<&str>,
        agent: &str,
    ) -> Attribution {
        let now = crate::types::now_ms();
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());

        // The claim target must be deterministic: an exact package hit
        // beats a name collision; among same-rank candidates (same-named
        // binaries in different directories coexisting is normal) take
        // the lexicographically smallest key — HashMap iteration order is
        // random and the attribution landing spot can't depend on luck
        // (a wrong target could even change after a restart)
        let existing_key = tools
            .values()
            .filter(|t| t.name == name || package.is_some_and(|p| t.package.as_deref() == Some(p)))
            .min_by_key(|t| {
                let exact = package.is_some_and(|p| t.package.as_deref() == Some(p));
                (u8::from(!exact), t.key.clone())
            })
            .map(|t| t.key.clone());
        let key = existing_key.unwrap_or_else(|| scan::stub_key(name, package));
        let tool = tools.entry(key.clone()).or_insert_with(|| CliTool {
            key: key.clone(),
            name: name.to_string(),
            path: String::new(),
            source: CliSource::Unknown,
            package: package.map(str::to_string),
            bins: None,
            version: None,
            latest: None,
            checked_at_ms: None,
            repository: None,
            install_cmd: None,
            installed_at_ms: None,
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
        });
        if version.is_some() && tool.version.is_none() {
            tool.version = version.map(str::to_string);
        }
        if tool.installed_at_ms.is_none() {
            tool.installed_at_ms = Some(now);
        }
        let merged = attribution::merge(
            tool.attribution.clone(),
            Evidence::AgentReport {
                agent: agent.to_string(),
                at_ms: now,
            },
        );
        tool.attribution = merged.clone();
        drop(tools);
        self.persist_cache();
        self.bump();
        merged
    }

    /// Merge the result of one full scan: fact fields follow the new
    /// scan; `latest` and automatic attribution keep old values unless
    /// the new evidence is stronger (a rescan must not throw a queried
    /// latest back to "not checked"). Report stubs (pending) are adopted
    /// into their real bodies by name/package (manual-layer config on a
    /// stub migrates to the real key, see adopt_orphaned_user_entries);
    /// pending stubs not scanned this round are kept (the install may
    /// still be running), and other vanished tools (uninstalled) are
    /// removed — with vanish protection (see the comments inside):
    /// unscanned during a scan race ≠ uninstalled.
    /// Returns whether anything actually changed (no persist and no
    /// broadcast when unchanged, so background scans don't spam events).
    pub fn apply_scan(&self, fresh: HashMap<String, CliTool>) -> bool {
        self.apply_scan_with(fresh, keeps_demo_entries(), &[])
    }

    /// Missing-aware entry of apply_scan (`run_cli_scan` only): `missing`
    /// is this round's roster-agent missing verdict (the conclusion of
    /// agent_meta::detect_missing — adapter kinds whose home-directory
    /// config evidence is present). Seed/report and other bypass
    /// entrances go through [`Self::apply_scan`] (empty missing
    /// semantics = they hold no config-evidence facts).
    pub fn apply_scan_missing(
        &self,
        fresh: HashMap<String, CliTool>,
        missing: &[agent_meta::AgentMetaKind],
    ) -> bool {
        self.apply_scan_with(fresh, keeps_demo_entries(), missing)
    }

    /// Parameterizable core of apply_scan (keep_demo lets tests verify
    /// both states; missing per [`Self::apply_scan_missing`])
    pub fn apply_scan_with(
        &self,
        fresh: HashMap<String, CliTool>,
        keep_demo: bool,
        missing: &[agent_meta::AgentMetaKind],
    ) -> bool {
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        // Roster adapter kinds scanned this round (the "this Agent is
        // wholly absent" half of the missing branch is held by the merge
        // layer itself: while fresh still has any entry of the same kind,
        // a vanished single shape is its own real uninstall and may not
        // squat via the missing branch)
        let fresh_kinds: std::collections::HashSet<agent_meta::AgentMetaKind> = fresh
            .values()
            .filter_map(|t| agent::meta_kind(&t.name, t.package.as_deref()))
            .collect();
        // Old pending stubs, indexed by (name, package)
        let pending: HashMap<(String, Option<String>), CliTool> = tools
            .iter()
            .filter(|(k, _)| k.starts_with("pending:"))
            .map(|(_, t)| ((t.name.clone(), t.package.clone()), t.clone()))
            .collect();

        let mut merged: HashMap<String, CliTool> = HashMap::new();
        for (key, mut new_tool) in fresh {
            // Adopt a matching report stub (attribution carried into the
            // real body): exact (name, package) first, then name-only
            // fallback — Agent reports often omit the package (or write
            // a bare name), and exact-only matching would leave the stub
            // hanging forever, duplicating the real body with attribution
            // trapped on a ghost
            if new_tool.attribution.kind == AttributionKind::Unknown {
                let exact = pending.get(&(new_tool.name.clone(), new_tool.package.clone()));
                let stub = exact.or_else(|| {
                    pending
                        .iter()
                        .find(|((n, p), _)| *n == new_tool.name && p.is_none())
                        .map(|(_, t)| t)
                });
                if let Some(stub) = stub {
                    new_tool.attribution = stub.attribution.clone();
                    if new_tool.installed_at_ms.is_none() {
                        new_tool.installed_at_ms = stub.installed_at_ms;
                    }
                }
            }
            if let Some(old) = tools.get(&key) {
                if new_tool.latest.is_none() {
                    new_tool.latest = old.latest.clone();
                    // The check timestamp lives and dies with latest:
                    // keeping the old version requires keeping "when it
                    // was checked"
                    new_tool.checked_at_ms = old.checked_at_ms;
                }
                if new_tool.version.is_none() {
                    // Version likewise: a transient probe/metadata failure
                    // this round must not knock a known version back to
                    // "version unknown" (hit on a real machine with
                    // tapd-cli — one probe hiccup lost it). Successful
                    // reads always overwrite; freshness semantics
                    // unchanged
                    new_tool.version = old.version.clone();
                }
                // Registry metadata (description/license/version
                // history) is written by the server, not produced by the
                // scan: fresh is always None, keep the old value (same
                // as latest — a rescan must not wipe a queried
                // description/history). used_by is not in this list:
                // dep_index mounts it onto fresh before apply_scan, so
                // the fresh value is this round's recomputed result
                if new_tool.description.is_none() {
                    new_tool.description = old.description.clone();
                }
                if new_tool.license.is_none() {
                    new_tool.license = old.license.clone();
                }
                if new_tool.version_history.is_none() {
                    new_tool.version_history = old.version_history.clone();
                }
                // Agent-identification merge (identification = built-in
                // list + manual marking; dependency sniffing deleted): a
                // fresh list hit (Some(Known)) overwrites directly; with
                // fresh None the old value is kept, the sole exception
                // being an old Sniffed — the legacy sniffing verdict
                // downgrades to None and heals itself out (the scan
                // pipeline no longer produces Sniffed; legacy cache
                // entries clear out automatically on the first scan, no
                // migration needed); old Known values stay untouched
                if new_tool.agent_confidence.is_none()
                    && old.agent_confidence != Some(AgentConfidence::Sniffed)
                {
                    new_tool.agent_confidence = old.agent_confidence;
                }
                if new_tool.file_size.is_none() {
                    new_tool.file_size = old.file_size;
                }
                if new_tool.code_signed.is_none() {
                    new_tool.code_signed = old.code_signed;
                }
                // Agent metadata (login_state/mcp_servers) is
                // deliberately **not** in this list: probing reruns
                // unconditionally at the tail of every scan pipeline and
                // overwrites directly (see agent_meta.rs — login states
                // rotate and MCP mounts change at any time; keeping old
                // = lying with stale facts; fresh None overwrites too —
                // a probe failure showing "unknown" is more honest than
                // showing the old value)
                new_tool.attribution = attribution::merge_attribution(
                    old.attribution.clone(),
                    new_tool.attribution.clone(),
                );
            }
            merged.insert(key, new_tool);
        }
        // Unadopted pending stubs are kept (the install may still be
        // running or outside scan scope); a stub without a package name
        // counts as adopted once any same-named tool appears in fresh
        // (no ghosts left behind)
        let uncovered: Vec<CliTool> = pending
            .into_iter()
            .filter(|((name, package), _)| match package {
                Some(_) => !fresh_ids_explicit(&merged, name, package),
                None => !merged.values().any(|t| t.name == *name),
            })
            .map(|(_, stub)| stub)
            .collect();
        for stub in uncovered {
            merged.insert(stub.key.clone(), stub);
        }
        // Demo tools injected by NOTERM_SEED_DEMO (demo:-prefixed keys)
        // survive scans — only when the acceptance environment enabled
        // it; otherwise the real scan clears them (fake data must not be
        // baked into the real cache)
        if keep_demo {
            for (k, t) in tools.iter() {
                if k.starts_with("demo:") {
                    merged.insert(k.clone(), t.clone());
                }
            }
        }
        // Vanish protection (the codex incident): unscanned this round ≠
        // uninstalled. The reify stage of npm-family package-manager
        // updates/installs first renames the old bin symlink away and
        // only builds the new link seconds later; a scan running or
        // finishing inside that gap misses the tool — the old
        // implementation deleted unconditionally, and codex evaporated
        // entirely in the race against a rescan following another tool's
        // action (user's view: after updating, the tool vanished from
        // the manifest). Three defenses; hitting any one keeps the old
        // entry one more round: ① the key has an action in flight —
        // within a NoTerm-initiated update/uninstall window the
        // half-updated state is expected, and the entry is the action's
        // closing rescan's business; ② the binary path is still on disk
        // (symlink_metadata doesn't follow symlinks — the link itself
        // being present counts; a broken link is better kept one extra
        // round than wrongly deleted) — real uninstall paths (npm/brew
        // uninstall, Trash) always delete the path; while the file is
        // there, the scan has no say in declaring death; ③ the
        // roster-agent missing state (see the comments inside the loop).
        // The protection only trusts non-empty paths; pending stubs
        // (adoption logic owns their lifecycle) and demo entries
        // (keep_demo owns them) don't apply.
        {
            let active = self.active_actions.snapshot();
            for (k, t) in tools.iter() {
                if merged.contains_key(k) || k.starts_with("pending:") || k.starts_with("demo:") {
                    continue;
                }
                let on_disk = !t.path.is_empty() && std::fs::symlink_metadata(&t.path).is_ok();
                if active.contains_key(k) || on_disk {
                    merged.insert(k.clone(), t.clone());
                    continue;
                }
                // ③ The missing branch: home-directory config evidence
                // present (the verdict comes in from
                // agent_meta::detect_missing per adapter kind) and the
                // kind wholly absent this round → last round's entry is
                // kept as-is and flagged cli_missing=true. What's kept
                // are last round's scan facts (key/name/source/version
                // verbatim, not this round's product); continued absence
                // is idempotent (same value, no broadcast); when the
                // binary reappears, the fresh entry overwrites normally
                // and the flag clears itself. Config also cleaned up
                // (the verdict excludes the kind) = the user cleaned
                // house thoroughly, falling through to normal deletion
                // below.
                if let Some(kind) = agent::meta_kind(&t.name, t.package.as_deref())
                    && missing.contains(&kind)
                    && !fresh_kinds.contains(&kind)
                {
                    let mut kept = t.clone();
                    kept.cli_missing = true;
                    merged.insert(k.clone(), kept);
                }
            }
        }
        if *tools == merged {
            return false;
        }
        // Identity-key changes (e.g. a classification fix pipx→
        // standalone) orphan the manual-layer config on the old key —
        // when the key vanishes but a same-named real body exists, it is
        // claimed by name with field-level filling (existing config not
        // overwritten). Pending stubs participate too: when a stub
        // disappears by adoption, the manual-layer config the user wrote
        // on the stub entry (within the window between a report and the
        // next scan) also migrates by name — it must not silently
        // evaporate. Lock order: tools is released before taking user,
        // same direction as set_user's tools→user, no AB-BA.
        // The vanished tool's action-output archive is cleared as well
        // (an in-memory record shouldn't outlive the tool)
        self.last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| merged.contains_key(k));
        let vanished: Vec<(String, CliTool)> = tools
            .iter()
            .filter(|(k, t)| {
                !k.starts_with("demo:") && !merged.contains_key(*k) && !t.name.is_empty()
            })
            .map(|(k, t)| (k.clone(), t.clone()))
            .collect();
        *tools = merged;
        drop(tools);
        if !vanished.is_empty() {
            self.adopt_orphaned_user_entries(vanished);
        }
        self.persist_cache();
        self.bump();
        true
    }

    /// Startup purge: remove all `demo:`-prefixed demo entries (called
    /// during setup, before the first scan, when NOTERM_SEED_DEMO is
    /// unset). The fake entries injected by seed_cli_demo are designed
    /// to survive scans in sessions carrying the env and would be baked
    /// into cli-cache.json — later sessions without the env (including
    /// release builds) must not let acceptance fake data mingle with the
    /// real manifest (before the first scan the UI already shows the
    /// manifest from cache; waiting for the scan would leak fake data).
    /// Both the cache layer and in-memory state are cleaned; the manual
    /// layer cli-user.json should theoretically never hold demo keys —
    /// cleaned too if found. Returns whether entries were removed
    /// (idempotent with no demo entries: no archive touch, no
    /// broadcast).
    pub fn purge_demo_entries(&self) -> bool {
        let mut changed = false;
        {
            // Lock-order hard rule: tools → last_logs / user (same
            // direction as apply_scan / set_user)
            let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            let before = tools.len();
            tools.retain(|k, _| !k.starts_with("demo:"));
            if tools.len() != before {
                changed = true;
                // The vanished entries' action-output archive is cleared
                // too (an in-memory record shouldn't outlive the tool)
                self.last_logs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|k, _| !k.starts_with("demo:"));
            }
        }
        {
            let mut user = self.user.lock().unwrap_or_else(|e| e.into_inner());
            let before = user.len();
            user.retain(|k, _| !k.starts_with("demo:"));
            if user.len() != before {
                changed = true;
            }
        }
        if changed {
            self.persist_cache();
            self.persist_user();
            self.bump();
        }
        changed
    }

    /// A same-named real body claims the vanished tool's old manual-layer
    /// config: only empty fields are filled (note/attribution/
    /// repository/custom commands); boolean flags carry over only when
    /// the old value is true. The claiming side covers two sources — old
    /// keys from identity changes and adopted pending-stub keys; when
    /// multiple same-named real bodies exist, the lexicographically
    /// smallest key wins (HashMap iteration order is random; adoption
    /// can't depend on luck). Nothing to claim (no same-named real body
    /// either) → kept as-is — the config is still there when a reinstall
    /// brings the tool back.
    /// Agent metadata (login_state/mcp_servers) takes no part in
    /// adoption: they are scan-fact-layer fields, unconditionally
    /// re-probed every round, with no retention value (the opposite of
    /// the manual layer's "never rebuilt" semantics).
    fn adopt_orphaned_user_entries(&self, vanished: Vec<(String, CliTool)>) {
        let tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        let mut user = self.user.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        for (old_key, old_tool) in vanished {
            let Some(orphan) = user.get(&old_key).cloned() else {
                continue;
            };
            let Some(target) = tools
                .values()
                .filter(|t| t.name == old_tool.name && t.key != old_key)
                .map(|t| t.key.clone())
                .min()
            else {
                continue;
            };
            let entry = user.entry(target).or_default();
            if entry.note.is_none() {
                entry.note = orphan.note;
            }
            if entry.attribution.is_none() {
                entry.attribution = orphan.attribution;
            }
            if entry.repo_url.is_none() {
                entry.repo_url = orphan.repo_url;
            }
            if entry.check_cmd.is_none() {
                entry.check_cmd = orphan.check_cmd;
            }
            if entry.update_cmd.is_none() {
                entry.update_cmd = orphan.update_cmd;
            }
            if entry.kind.is_none() {
                entry.kind = orphan.kind;
            }
            entry.ignored |= orphan.ignored;
            entry.pinned |= orphan.pinned;
            user.remove(&old_key);
            changed = true;
        }
        drop(user);
        drop(tools);
        if changed {
            self.persist_user();
        }
    }

    /// Scan-in-progress flag (the UI can show a scanning state)
    pub fn scanning(&self) -> bool {
        self.scanning.load(Ordering::SeqCst)
    }

    /// CAS scan-lock acquisition: true = acquired (starting), false = a
    /// scan is already running
    pub fn start_scanning(&self) -> bool {
        self.scanning
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn set_scanning(&self, v: bool) {
        self.scanning.store(v, Ordering::SeqCst);
    }

    /// Redrive registration while a scan is in flight (called by
    /// run_cli_scan's CAS early-exit path)
    pub fn request_scan_redrive(&self) {
        self.scan_redrive.store(true, Ordering::SeqCst);
    }

    /// Take the redrive flag as the scan wraps up: true = requests were
    /// turned away in the meantime, one more round is needed
    pub fn take_scan_redrive(&self) -> bool {
        self.scan_redrive.swap(false, Ordering::SeqCst)
    }

    fn persist_cache(&self) {
        let Some(path) = &self.cache_path else { return };
        let tools: Vec<CliTool> = self
            .tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let file = store::CliCacheFile {
            version: store::FILE_VERSION,
            tools,
        };
        let _guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store::write_json_atomic(path, &file);
    }

    fn persist_user(&self) {
        let Some(path) = &self.user_path else { return };
        let file = store::CliUserFile {
            version: store::FILE_VERSION,
            entries: self.user.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        };
        let _guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store::write_json_atomic(path, &file);
    }
}

fn manual_to_attribution(m: &ManualAttribution) -> Attribution {
    match m {
        ManualAttribution::Mine => Attribution {
            kind: AttributionKind::Manual,
            agent: None,
            evidence: None,
            at_ms: None,
        },
        ManualAttribution::Ai { agent } => Attribution {
            kind: AttributionKind::ManualAi,
            agent: agent.clone(),
            evidence: None,
            at_ms: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(key: &str, name: &str) -> CliTool {
        CliTool {
            key: key.into(),
            name: name.into(),
            path: format!("/bin/{name}"),
            source: CliSource::Standalone,
            package: None,
            bins: None,
            version: Some("1.0.0".into()),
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
            cli_missing: false,
            attribution: Attribution::unknown(),
        }
    }

    #[test]
    fn source_tag_is_stable() {
        assert_eq!(CliSource::Homebrew.tag(), "brew");
        assert_eq!(CliSource::Standalone.tag(), "bin");
        assert_eq!(CliSource::Pnpm.tag(), "pnpm");
        assert_eq!(CliSource::Bun.tag(), "bun");
        assert_eq!(CliSource::Npx.tag(), "npx");
    }

    /// Leniency matrix of repository parsing: detail-page manual input,
    /// install-script URLs, and SSH forms must all be accepted
    #[test]
    fn parse_repo_url_accepts_real_world_shapes() {
        let p = |s: &str| parse_repo_url(s).map(|(k, r)| (format!("{k:?}"), r));
        assert_eq!(
            p("https://github.com/owner/repo"),
            Some(("GitHub".into(), "owner/repo".into()))
        );
        assert_eq!(
            p("github.com/owner/repo"),
            Some(("GitHub".into(), "owner/repo".into()))
        );
        // .git suffix and trailing slash
        assert_eq!(
            p("https://github.com/owner/repo.git/"),
            Some(("GitHub".into(), "owner/repo".into()))
        );
        // Install-script deep-path truncation: cnb's /-/ and github's
        // releases/raw
        assert_eq!(
            p("https://cnb.cool/tapd.cn/skills/tapd-cli/-/git/raw/main/install.sh"),
            Some(("Cnb".into(), "tapd.cn/skills/tapd-cli".into()))
        );
        assert_eq!(
            p("https://github.com/o/r/releases/download/v1/install.sh"),
            Some(("GitHub".into(), "o/r".into()))
        );
        assert_eq!(
            p("https://raw.githubusercontent.com/o/r/main/install.sh"),
            Some(("GitHub".into(), "o/r".into()))
        );
        // SSH form (generic host → normalized full URL)
        assert_eq!(
            p("git@gitlab.com:o/r.git"),
            Some(("Git".into(), "https://gitlab.com/o/r".into()))
        );
        // Self-hosted host → generic git fallback (repo field is the
        // full URL)
        assert_eq!(
            p("https://git.mycorp.dev/team/tool"),
            Some(("Git".into(), "https://git.mycorp.dev/team/tool".into()))
        );
        // Unparseable: empty, no path, no dot in the host
        assert_eq!(p(""), None);
        assert_eq!(p("https://github.com"), None);
        assert_eq!(p("localhost/repo"), None);
    }

    /// End-to-end semantics of version-source decoupling: a standalone
    /// tool with a repository address → checkable lights up, the manual
    /// layer overrides the automatic-layer inference, clearing falls
    /// back
    #[test]
    fn repo_url_enables_checkable_and_user_overrides_inferred() {
        let state = CliState::new(None, None);
        let mut t = tool("bin:tapd:tapd", "tapd");
        t.repository = Some("https://cnb.cool/tapd.cn/skills/tapd-cli".into());
        state.apply_scan(HashMap::from([("bin:tapd:tapd".into(), t)]));
        let snap = state.snapshot();
        // The automatic layer's inference takes effect immediately
        assert!(snap.tools[0].checkable);
        assert!(snap.tools[0].repo_url.is_some());

        // Manual-layer override
        state.set_user(
            "bin:tapd:tapd",
            CliUserPatch {
                repo_url: Some("github.com/other/tapd".into()),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].repo_url.as_deref(),
            Some("github.com/other/tapd")
        );
        let vs = status::version_source(&snap.tools[0].tool, snap.tools[0].repo_url.as_deref());
        assert_eq!(
            vs,
            Some(VersionSource::GitRepo {
                host: GitHostKind::GitHub,
                repo: "other/tapd".into()
            })
        );

        // Empty string clears → fall back to the automatic layer
        state.set_user(
            "bin:tapd:tapd",
            CliUserPatch {
                repo_url: Some(String::new()),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert!(
            snap.tools[0]
                .repo_url
                .as_deref()
                .is_some_and(|u| u.contains("cnb.cool"))
        );
    }

    /// Honest binding semantics: rebinding/unbinding that changes the
    /// effective version source → the old latest and checked_at are
    /// voided together (status back to "not checked", conclusions
    /// requeried and refilled); saving the same value doesn't trigger —
    /// a form persisted verbatim must not wipe already-queried
    /// conclusions
    #[test]
    fn repo_rebinding_invalidates_stale_latest() {
        let state = CliState::new(None, None);
        let key = "bin:tman:tman";
        state.apply_scan(HashMap::from([(key.into(), tool(key, "tman"))]));
        let checked = |state: &CliState| {
            let e = &state.snapshot().tools[0];
            (e.tool.latest.clone(), e.tool.checked_at_ms, e.status)
        };

        // Under the old binding (github.com/a/b): queried and stamped
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some("github.com/a/b".into()),
                ..Default::default()
            },
        );
        state.set_latest(HashMap::from([(key.to_string(), Some("0.4.0".into()))]));
        let (latest, at, status) = checked(&state);
        assert_eq!(latest.as_deref(), Some("0.4.0"));
        assert!(
            at.is_some(),
            "a found version gets its check timestamp stamped"
        );
        assert_eq!(status, Some(CliStatus::UpToDate));

        // Rebinding (new value non-empty and ≠ old): latest/checked_at
        // cleared, status back to not checked
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some("github.com/other/tman".into()),
                ..Default::default()
            },
        );
        assert_eq!(
            checked(&state),
            (None, None, Some(CliStatus::NotChecked)),
            "old conclusions must be voided after rebinding"
        );

        // Saving the same value: no trigger — already-queried conclusions
        // aren't wiped repeatedly by a verbatim form persist
        state.set_latest(HashMap::from([(key.to_string(), Some("0.5.0".into()))]));
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some("github.com/other/tman".into()),
                ..Default::default()
            },
        );
        let (latest, at, status) = checked(&state);
        assert_eq!(latest.as_deref(), Some("0.5.0"));
        assert!(
            at.is_some(),
            "same-value save leaves the check timestamp alone"
        );
        assert_eq!(status, Some(CliStatus::UpToDate));

        // Unbinding (empty-string clear, no automatic layer to fall back
        // to → effective binding becomes None): cleared as well — with
        // no queryable source, a leftover latest only shows a stale
        // comparison
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some(String::new()),
                ..Default::default()
            },
        );
        assert_eq!(
            checked(&state),
            (None, None, None),
            "no update source after unbinding, no status (and certainly no stale comparison kept)"
        );
    }

    /// Manual AI marking without an Agent name must still hold:
    /// kind=manual_ai is independent of manual; the presentation layer
    /// no longer infers "installed by AI" from the presence of an agent
    /// name (real-machine feedback: leaving the name blank fell back to
    /// "I installed it", feeling like a forced name)
    #[test]
    fn manual_ai_without_agent_name_keeps_ai_kind() {
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        state.set_user(
            "bin:x:x",
            CliUserPatch {
                attribution: Some(ManualAttribution::Ai { agent: None }),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::ManualAi
        );
        assert_eq!(snap.tools[0].tool.attribution.agent, None);

        // With a name: same kind, the name travels along
        state.set_user(
            "bin:x:x",
            CliUserPatch {
                attribution: Some(ManualAttribution::Ai {
                    agent: Some("Claude Code".into()),
                }),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::ManualAi
        );
        assert_eq!(
            snap.tools[0].tool.attribution.agent.as_deref(),
            Some("Claude Code")
        );

        // Same confidence tier as manual: same rank doesn't overwrite
        // each other (equal ranks keep the old)
        let manual = Attribution {
            kind: AttributionKind::Manual,
            agent: None,
            evidence: None,
            at_ms: None,
        };
        let manual_ai = Attribution {
            kind: AttributionKind::ManualAi,
            ..manual.clone()
        };
        assert_eq!(manual.rank(), manual_ai.rank());
    }

    #[test]
    fn user_layer_overrides_attribution_and_flags() {
        let dir = std::env::temp_dir().join(format!("nt-cli-test-{}", std::process::id()));
        let state = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));

        let ok = state.set_user(
            "bin:x:x",
            CliUserPatch {
                note: Some("internal tool".into()),
                attribution: Some(ManualAttribution::Mine),
                clear_attribution: None,
                ignored: Some(true),
                pinned: None,
                check_cmd: None,
                update_cmd: None,
                repo_url: None,
                kind: None,
                clear_kind: None,
            },
        );
        assert!(ok);

        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        let e = &snap.tools[0];
        assert_eq!(e.tool.attribution.kind, AttributionKind::Manual);
        assert_eq!(e.note.as_deref(), Some("internal tool"));
        assert_eq!(e.status, Some(CliStatus::Ignored));

        // Rebuild the instance (simulating cache clear + rescan): the
        // manual layer restores from user.json, nothing lost
        let state2 = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        let snap2 = state2.snapshot();
        assert_eq!(
            snap2.tools[0].tool.attribution.kind,
            AttributionKind::Manual
        );
        assert!(snap2.tools[0].note.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_latest_only_touches_latest() {
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("npm:a:a".into(), {
            let mut t = tool("npm:a:a", "a");
            t.source = CliSource::Npm;
            t.package = Some("a".into());
            t
        })]));
        state.set_latest(HashMap::from([("npm:a:a".into(), Some("2.0.0".into()))]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.0.0"));
        assert_eq!(snap.tools[0].tool.version.as_deref(), Some("1.0.0"));
        assert_eq!(snap.tools[0].status, Some(CliStatus::UpdateAvailable));
    }

    /// Immediate version backfill: writes and broadcasts on change, no
    /// broadcast when unchanged, unknown keys are safe no-ops
    #[test]
    fn set_version_writes_and_bumps_only_on_change() {
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        let seq0 = state.snapshot().seq;
        state.set_version("bin:x:x", "2.0.0".into());
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.version.as_deref(), Some("2.0.0"));
        assert!(snap.seq > seq0, "a value change must broadcast");
        let seq1 = snap.seq;
        // Same-value rewrite: no broadcast (apply_scan doesn't bump on a
        // changeless rescan either — don't refresh the UI for nothing)
        state.set_version("bin:x:x", "2.0.0".into());
        assert_eq!(state.snapshot().seq, seq1);
        // Unknown key: no-op, no panic
        state.set_version("nope", "9.9.9".into());
        assert_eq!(state.snapshot().seq, seq1);
    }

    /// Vanish-protection regression (the codex incident): unscanned this
    /// round ≠ uninstalled. Shape one: inside the npm reify gap the old
    /// link is already moved and the new one not yet built — by the time
    /// the scan ends the new link is back (scans are far slower than
    /// npm), the binary path is on disk again → the entry must be kept
    /// one more round; only when the path truly vanishes (uninstall
    /// deleting the link) may it be cleared
    #[test]
    fn apply_scan_keeps_unscanned_entry_while_binary_on_disk() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.path = "/bin/ls".into(); // a path really on disk (always present on darwin test machines)
        state.apply_scan(HashMap::from([(
            "npm:@openai/codex:codex".into(),
            t.clone(),
        )]));
        // Empty scan (nothing found) + path still present → keep; keeping
        // = no change (no broadcast, no persist — the verdict is read
        // from the snapshot, not the return value; the old implementation
        // deleted the entry here and returned true)
        state.apply_scan(HashMap::new());
        let snap = state.snapshot();
        assert_eq!(
            snap.tools.len(),
            1,
            "an entry whose binary is still on disk cannot be cleared by a scan"
        );
        assert_eq!(snap.tools[0].tool.key, "npm:@openai/codex:codex");
        // Switch to a nonexistent path (simulating a real uninstall
        // deleting the link), then an empty scan → clearing allowed
        let mut gone = t.clone();
        gone.path = "/nonexistent/noterm-disappear-guard".into();
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), gone)]));
        assert!(state.apply_scan(HashMap::new()));
        assert_eq!(
            state.snapshot().tools.len(),
            0,
            "cleanup proceeds as usual once the path is truly gone"
        );
    }

    /// Vanish-protection regression, shape two: the scan's tail lands
    /// inside an action's execution window (the path is still in the
    /// reify gap, invisible on disk) — a key with an in-flight action is
    /// kept, and the entry is the action's closing rescan's business;
    /// once the action ends and the path is still gone → the next round
    /// cleans up as usual
    #[test]
    fn apply_scan_keeps_unscanned_entry_while_action_in_flight() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.path = "/nonexistent/noterm-codex-reify-gap".into();
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), t)]));
        // Action in flight (a NoTerm-initiated update is running, the bin
        // symlink is being moved aside by npm) + empty scan
        assert!(
            state
                .active_actions
                .insert_if_absent("npm:@openai/codex:codex", action::CliAction::Update)
        );
        state.apply_scan(HashMap::new());
        assert_eq!(
            state.snapshot().tools.len(),
            1,
            "an entry with an in-flight action cannot be cleared by a concurrent scan"
        );
        // Action ended, path still nonexistent (real-uninstall shape) →
        // clearing allowed
        state.active_actions.remove("npm:@openai/codex:codex");
        assert!(state.apply_scan(HashMap::new()));
        assert_eq!(state.snapshot().tools.len(), 0);
    }

    /// Empty-path entries get no vanish protection (the protection only
    /// trusts non-empty paths — an empty path can't be re-verified, so
    /// the old "unscanned means removed" semantics stand; pending stubs
    /// have their own adoption logic managing their lifecycle)
    #[test]
    fn apply_scan_disappear_guard_requires_path() {
        let state = CliState::new(None, None);
        let mut t = tool("bin:legacy:legacy", "legacy");
        t.path = String::new();
        state.apply_scan(HashMap::from([("bin:legacy:legacy".into(), t)]));
        assert!(state.apply_scan(HashMap::new()));
        assert_eq!(state.snapshot().tools.len(), 0);
    }

    /// Roster-agent missing state (the third independent branch of
    /// vanish protection): home-directory config evidence present but
    /// not scanned this round → last round's cached entry is kept as-is
    /// and flagged cli_missing=true (key/name/source/version/latest are
    /// all last round's scan facts, unmodified by the missing state);
    /// another round with the same verdict is idempotent (no change, no
    /// broadcast).
    #[test]
    fn apply_scan_marks_roster_agent_missing_when_verdict_present() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.package = Some("@openai/codex".into());
        t.version = Some("1.2.0".into());
        t.latest = Some("1.3.0".into());
        // Path not on disk (defense ② doesn't hit), no in-flight action
        // (① doesn't hit) — only the missing branch can keep it
        t.path = "/nonexistent/noterm-missing-codex".into();
        let key = t.key.clone();
        state.apply_scan(HashMap::from([(key.clone(), t)]));

        use agent_meta::AgentMetaKind as K;
        assert!(state.apply_scan_missing(HashMap::new(), &[K::Codex]));
        let e = &state.snapshot().tools[0];
        assert_eq!(e.tool.key, key, "entry kept in the manifest");
        assert!(e.tool.cli_missing, "missing flag set");
        assert_eq!(e.tool.name, "codex");
        assert_eq!(
            e.tool.version.as_deref(),
            Some("1.2.0"),
            "old facts kept verbatim"
        );
        assert_eq!(
            e.tool.latest.as_deref(),
            Some("1.3.0"),
            "the queried latest survives with the entry"
        );

        // Idempotent: continued absence next round means no change (no
        // persist, no broadcast)
        assert!(!state.apply_scan_missing(HashMap::new(), &[K::Codex]));
        assert!(state.snapshot().tools[0].tool.cli_missing);
    }

    /// The missing verdict's boundary is held by the merge layer itself:
    /// even when the verdict says missing, any entry of that kind in
    /// this round's fresh (another install shape alive) → the vanished
    /// one is deleted as usual (that's a single shape's real uninstall,
    /// not Agent-missing)
    #[test]
    fn apply_scan_missing_branch_requires_kind_absent_from_fresh() {
        let state = CliState::new(None, None);
        let mut npm_form = tool("npm:@openai/codex:codex", "codex");
        npm_form.package = Some("@openai/codex".into());
        npm_form.path = "/nonexistent/noterm-codex-npm".into();
        let mut bin_form = tool("bin:codex:/usr/local/bin", "codex");
        bin_form.path = "/nonexistent/noterm-codex-bin".into();
        state.apply_scan(HashMap::from([
            (npm_form.key.clone(), npm_form),
            (bin_form.key.clone(), bin_form.clone()),
        ]));
        // This round scanned only the bin shape + a verdict mistakenly
        // giving Codex → the npm shape is still deleted as a real
        // uninstall
        let fresh: HashMap<String, CliTool> = HashMap::from([(bin_form.key.clone(), bin_form)]);
        use agent_meta::AgentMetaKind as K;
        assert!(state.apply_scan_missing(fresh, &[K::Codex]));
        let snap = state.snapshot();
        let keys: Vec<&str> = snap.tools.iter().map(|e| e.tool.key.as_str()).collect();
        assert_eq!(keys, vec!["bin:codex:/usr/local/bin"]);
        assert!(!snap.tools[0].tool.cli_missing);
    }

    /// Real-uninstall semantics unchanged: an empty verdict (config
    /// absent = the user cleaned up thoroughly) → vanishing deletes as
    /// usual, the missing branch doesn't claim it
    #[test]
    fn apply_scan_still_deletes_gone_agent_without_missing_verdict() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.package = Some("@openai/codex".into());
        t.path = "/nonexistent/noterm-codex-real-uninstall".into();
        state.apply_scan(HashMap::from([(t.key.clone(), t)]));
        assert!(state.apply_scan_missing(HashMap::new(), &[]));
        assert_eq!(
            state.snapshot().tools.len(),
            0,
            "config absent = real uninstall, cleanup as usual"
        );
    }

    /// The binary returns: the fresh entry overwrites normally and the
    /// missing flag clears itself (fresh fact fields win; the existing
    /// keep-old semantics are unaffected by the missing branch)
    #[test]
    fn apply_scan_clears_missing_flag_when_binary_returns() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.package = Some("@openai/codex".into());
        t.path = "/nonexistent/noterm-codex-return".into();
        t.latest = Some("1.3.0".into());
        let key = t.key.clone();
        state.apply_scan(HashMap::from([(key.clone(), t)]));
        use agent_meta::AgentMetaKind as K;
        state.apply_scan_missing(HashMap::new(), &[K::Codex]);
        assert!(state.snapshot().tools[0].tool.cli_missing);

        // A new round after reinstall scans it: cli_missing=false
        // overwrites, the version takes this round's facts
        let mut back = tool("npm:@openai/codex:codex", "codex");
        back.package = Some("@openai/codex".into());
        back.version = Some("1.3.0".into());
        state.apply_scan_missing(HashMap::from([(key, back)]), &[]);
        let e = &state.snapshot().tools[0];
        assert!(
            !e.tool.cli_missing,
            "back to normal once the binary returns"
        );
        assert_eq!(e.tool.version.as_deref(), Some("1.3.0"));
    }

    /// cli_missing serialization contract: serde default keeps old
    /// archives compatible (missing field = false), false doesn't persist
    /// the key (snapshot/cache noise control), true serializes into the
    /// snapshot for the frontend to consume
    #[test]
    fn cli_missing_field_is_additive_and_backward_compatible() {
        let t = tool("npm:x:x", "x");
        let json = serde_json::to_string(&t).unwrap();
        assert!(!json.contains("cli_missing"), "false does not serialize");
        let back: CliTool = serde_json::from_str(&json).unwrap();
        assert!(
            !back.cli_missing,
            "old archive missing the field deserializes as false"
        );

        let mut flagged = t.clone();
        flagged.cli_missing = true;
        let json2 = serde_json::to_string(&flagged).unwrap();
        assert!(json2.contains("cli_missing"));
        let back2: CliTool = serde_json::from_str(&json2).unwrap();
        assert!(back2.cli_missing);
    }

    /// Scan-redrive flag contract: request sets it, take consumes it
    /// once and resets (run_cli_scan's CAS early-exit path and wrap-up
    /// path each call one end; multiple requests merge into one
    /// redrive)
    #[test]
    fn scan_redrive_flag_request_take_contract() {
        let state = CliState::new(None, None);
        assert!(!state.take_scan_redrive(), "no redrive without a request");
        state.request_scan_redrive();
        state.request_scan_redrive();
        assert!(
            state.take_scan_redrive(),
            "redrive with a request (multiple merged into one)"
        );
        assert!(!state.take_scan_redrive(), "taking resets the flag");
    }

    /// Action-archive persistence: end writes the terminal state, and a
    /// restart (a new CliState on the same paths) can review it; a pure
    /// in-memory mode (no cache path) persists nothing and doesn't panic
    #[test]
    fn action_logs_persist_across_restart() {
        let dir = std::env::temp_dir().join(format!("nt-cli-alogs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let state = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
            state.begin_action_log("bin:x:x", "update");
            state.append_action_log("bin:x:x", "downloading 50%\n");
            state.append_action_log("bin:x:x", "Error: 403 rate limited\n");
            state.end_action_log("bin:x:x", false);
            assert!(
                dir.join("cli-action-logs.json").exists(),
                "the terminal-state moment must persist"
            );
        }
        // "Restart": a new instance on the same paths, cold-opening the
        // last session's terminal action states
        let state2 = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        let log = state2
            .action_log("bin:x:x")
            .expect("archive reviewable after restart");
        assert!(!log.running);
        assert_eq!(log.ok, Some(false));
        assert!(log.text.contains("403"));
        assert_eq!(log.kind, "update");
        // Pure in-memory mode (tests without paths): nothing persisted,
        // end doesn't panic
        let bare = CliState::new(None, None);
        bare.begin_action_log("k", "update");
        bare.end_action_log("k", true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn report_install_creates_stub_and_upgrades() {
        let state = CliState::new(None, None);
        let a1 = state.report_install("newcli", Some("newcli"), Some("0.1.0"), "Claude Code");
        assert_eq!(a1.kind, AttributionKind::Agent);
        assert_eq!(a1.agent.as_deref(), Some("Claude Code"));

        // A second report doesn't downgrade the attribution; after the
        // scan adopts the stub, reporting still keeps Agent
        let mut t = tool(&scan::stub_key("newcli", Some("newcli")), "newcli");
        t.attribution = a1.clone();
        state.apply_scan(HashMap::from([(
            scan::stub_key("newcli", Some("newcli")),
            t,
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.attribution.kind, AttributionKind::Agent);
        assert_eq!(snap.tools[0].tool.version.as_deref(), Some("0.1.0"));
    }

    /// IPC round-trip: clear semantics must be expressible over JSON
    /// (regression lock for the serde double-option trap — `{"note":
    /// null}` is "don't touch", the empty string is clear)
    #[test]
    fn user_patch_json_round_trip_expresses_clear() {
        let p: CliUserPatch = serde_json::from_str(r#"{"note": null}"#).expect("valid payload");
        assert_eq!(p.note, None, "null = don't touch (not clear)");
        let p: CliUserPatch = serde_json::from_str(r#"{"note": ""}"#).unwrap();
        assert_eq!(p.note.as_deref(), Some(""), "empty string = clear");
        let p: CliUserPatch =
            serde_json::from_str(r#"{"attribution": null, "clear_attribution": true}"#).unwrap();
        assert!(p.attribution.is_none(), "attribution null = don't touch");
        assert_eq!(
            p.clear_attribution,
            Some(true),
            "clearing goes through the explicit boolean"
        );

        // Engine-side application: empty string clears the note,
        // clear_attribution clears the attribution
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        state.set_user(
            "bin:x:x",
            CliUserPatch {
                note: Some("internal tool".into()),
                attribution: Some(ManualAttribution::Mine),
                ..Default::default()
            },
        );
        assert!(state.set_user(
            "bin:x:x",
            CliUserPatch {
                note: Some("".into()),
                clear_attribution: Some(true),
                ..Default::default()
            },
        ));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].note, None, "empty string clears the note");
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::Unknown
        );
    }

    /// AB-BA deadlock regression lock: a GUI manual-layer write and an
    /// HTTP manifest read running concurrently — both must finish within
    /// the 3-second watchdog
    #[test]
    fn snapshot_and_set_user_concurrent_without_deadlock() {
        let state = std::sync::Arc::new(CliState::new(None, None));
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        let a = std::sync::Arc::clone(&state);
        let writer = std::thread::spawn(move || {
            for i in 0..200 {
                let patch = CliUserPatch {
                    note: Some(format!("n{i}")),
                    ..Default::default()
                };
                assert!(a.set_user("bin:x:x", patch));
            }
        });
        let b = std::sync::Arc::clone(&state);
        let reader = std::thread::spawn(move || {
            for _ in 0..200 {
                let _ = b.snapshot();
            }
        });
        let (w, r) = (
            std::thread::spawn(move || writer.join()),
            std::thread::spawn(move || reader.join()),
        );
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            w.join().unwrap().is_ok(),
            "writer thread didn't finish within 300ms (deadlock)"
        );
        assert!(
            r.join().unwrap().is_ok(),
            "reader thread didn't finish within 300ms (deadlock)"
        );
    }

    /// An Agent report omitting the package → once the same-named real
    /// body is scanned, adoption happens by name, no ghost left
    #[test]
    fn packageless_report_stub_adopted_by_name() {
        let state = CliState::new(None, None);
        state.report_install("claude", None, Some("2.0.0"), "Claude Code");
        // The real body: same name but carrying a package (the scan
        // norm)
        let mut real = tool("npm:@scope/c:claude", "claude");
        real.source = CliSource::Npm;
        real.package = Some("@scope/c".into());
        state.apply_scan(HashMap::from([("npm:@scope/c:claude".into(), real)]));
        let snap = state.snapshot();
        assert_eq!(
            snap.tools.len(),
            1,
            "the ghost stub is adopted, not coexisting with the real body"
        );
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::Agent,
            "attribution carried into the real body"
        );
    }

    /// Manual-layer config on a pending stub migrates on adoption:
    /// within the window between an Agent report and the next scan, the
    /// note/custom commands the user wrote on the stub entry must not
    /// silently evaporate
    #[test]
    fn pending_stub_user_config_migrates_on_adoption() {
        let state = CliState::new(None, None);
        state.report_install("hello", Some("hello"), Some("1.0"), "agent");
        let stub_key = scan::stub_key("hello", Some("hello"));
        state.set_user(
            &stub_key,
            CliUserPatch {
                note: Some("installed for testing".into()),
                check_cmd: Some("hello --check".into()),
                ..Default::default()
            },
        );
        // The real body lands in the scan: the stub disappears, the
        // config should migrate by name
        let mut real = tool("brew:hello", "hello");
        real.source = CliSource::Homebrew;
        real.package = Some("hello".into());
        state.apply_scan(HashMap::from([("brew:hello".into(), real)]));
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        assert_eq!(
            snap.tools[0].note.as_deref(),
            Some("installed for testing"),
            "note migrates with adoption"
        );
        assert_eq!(snap.tools[0].check_cmd.as_deref(), Some("hello --check"));
    }

    /// report_install claim determinism: an exact package hit wins;
    /// among same-named candidates the lexicographically smallest key is
    /// taken (HashMap iteration order is random; the attribution landing
    /// spot can't depend on luck)
    #[test]
    fn report_install_claims_deterministically() {
        let state = CliState::new(None, None);
        let mut a = tool("bin:dup:/b", "dup");
        a.package = Some("zeta".into());
        let b = tool("bin:dup:/a", "dup");
        state.apply_scan(HashMap::from([
            ("bin:dup:/b".into(), a),
            ("bin:dup:/a".into(), b),
        ]));

        // The package hit wins even when its key sorts later
        state.report_install("dup", Some("zeta"), None, "agent");
        let claimed = state
            .snapshot()
            .tools
            .iter()
            .find(|t| t.tool.attribution.kind == AttributionKind::Agent)
            .map(|t| t.tool.key.clone())
            .unwrap();
        assert_eq!(
            claimed, "bin:dup:/b",
            "exact package hit beats key ordering"
        );

        // No package: two same-named candidates → the lexicographically
        // smallest key
        let state2 = CliState::new(None, None);
        let c = tool("bin:x:dup", "dup");
        let d = tool("bin:y:dup", "dup");
        state2.apply_scan(HashMap::from([
            ("bin:x:dup".into(), c),
            ("bin:y:dup".into(), d),
        ]));
        state2.report_install("dup", None, None, "agent");
        let claimed = state2
            .snapshot()
            .tools
            .iter()
            .find(|t| t.tool.attribution.kind == AttributionKind::Agent)
            .map(|t| t.tool.key.clone())
            .unwrap();
        assert_eq!(
            claimed, "bin:x:dup",
            "same-rank candidates take the lexicographically smallest key"
        );
    }

    /// Corrupt-archive / unknown-version quarantine: parse failure or an
    /// unrecognized version → renamed .corrupt to preserve the scene,
    /// in-memory degraded to empty; first run (file absent) and legal v1
    /// archives are left untouched
    #[test]
    fn bad_store_files_are_quarantined_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("nt-cli-quarantine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let user = dir.join("cli-user.json");
        let cache = dir.join("cli-cache.json");

        std::fs::write(&user, "{ not json").unwrap();
        std::fs::write(&cache, r#"{"version": 99, "tools": []}"#).unwrap();
        let state = CliState::new(Some(cache.clone()), Some(user.clone()));
        assert!(
            state.snapshot().tools.is_empty(),
            "corrupt archives degrade to empty"
        );
        assert!(
            user.with_extension("json.corrupt").exists(),
            "corrupt user archive quarantined"
        );
        assert!(
            cache.with_extension("json.corrupt").exists(),
            "unknown version quarantined"
        );
        assert!(
            !user.exists() && !cache.exists(),
            "in-place files have yielded"
        );

        // A legal v1 archive loads as usual and is preserved verbatim
        std::fs::write(&user, r#"{"version": 1, "entries": {}}"#).unwrap();
        let _ = CliState::new(Some(cache.clone()), Some(user.clone()));
        assert!(user.exists(), "legal archives are left untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_scan_demo_entries_follow_seed_flag() {
        // Demo retention is acceptance-environment-only: by default (no
        // NOTERM_SEED_DEMO) the real scan clears the fake data — demo
        // tools must not be baked into the real cache
        let state = CliState::new(None, None);
        state.apply_scan_with(
            HashMap::from([("demo:brew:gh:gh".into(), tool("demo:brew:gh:gh", "gh"))]),
            false,
            &[],
        );
        state.apply_scan_with(HashMap::new(), false, &[]);
        assert_eq!(
            state.snapshot().tools.len(),
            0,
            "default semantics: demo entries cleared"
        );

        // Acceptance semantics (keep_demo=true): survive scans
        state.apply_scan_with(
            HashMap::from([("demo:brew:gh:gh".into(), tool("demo:brew:gh:gh", "gh"))]),
            true,
            &[],
        );
        state.apply_scan_with(HashMap::new(), true, &[]);
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        assert_eq!(snap.tools[0].tool.name, "gh");
    }

    /// Startup purge: after an env-carrying acceptance session baked
    /// demo: fake entries into cli-cache.json, subsequent sessions
    /// without the env must clear them before the first scan — real data
    /// kept, manual-layer demo keys (theoretically never present,
    /// defensive cleanup) cleared too; idempotent when there are no
    /// demo entries
    #[test]
    fn purge_demo_entries_clears_seed_data_and_keeps_real() {
        let dir = std::env::temp_dir().join(format!("nt-cli-purge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        // A real entry + demo entries baked into the archive by an
        // acceptance session (= the cache end-state after that session's
        // first scan: real scan results coexisting with keep_demo'd
        // demo entries)
        let mut real = tool("brew:gh", "gh");
        real.source = CliSource::Homebrew;
        real.package = Some("gh".into());
        state.apply_scan_with(
            HashMap::from([
                ("brew:gh".into(), real),
                ("demo:brew:gh:gh".into(), tool("demo:brew:gh:gh", "gh")),
            ]),
            true,
            &[],
        );
        // Manual-layer config on a demo key (the defensive-cleanup
        // target) + normal config on the real key
        assert!(state.set_user(
            "demo:brew:gh:gh",
            CliUserPatch {
                note: Some("fake entry".into()),
                ..Default::default()
            },
        ));
        assert!(state.set_user(
            "brew:gh",
            CliUserPatch {
                note: Some("real tool".into()),
                ..Default::default()
            },
        ));
        assert_eq!(state.snapshot().tools.len(), 2);

        // Startup purge of an env-less session
        assert!(state.purge_demo_entries());
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1, "demo cleared, real entries kept");
        assert_eq!(snap.tools[0].tool.key, "brew:gh");
        // Manual-layer demo keys cleared along, real keys unaffected
        let user: store::CliUserFile =
            serde_json::from_str(&std::fs::read_to_string(dir.join("user.json")).unwrap()).unwrap();
        assert!(!user.entries.contains_key("demo:brew:gh:gh"));
        assert!(user.entries.contains_key("brew:gh"));
        // Purge persisted: after rebuilding the instance the fake data
        // no longer revives
        let state2 = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        let keys: Vec<String> = state2
            .snapshot()
            .tools
            .iter()
            .map(|e| e.tool.key.clone())
            .collect();
        assert_eq!(keys, vec!["brew:gh".to_string()]);

        // Idempotent: no archive touch and no broadcast when there are
        // no demo entries
        let seq = state2.snapshot().seq;
        assert!(!state2.purge_demo_entries());
        assert_eq!(state2.snapshot().seq, seq);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_scan_preserves_latest_and_upgrades_attribution() {
        let state = CliState::new(None, None);
        let mut old = tool("brew:gh", "gh");
        old.source = CliSource::Homebrew;
        old.latest = Some("2.101.0".into());
        state.apply_scan(HashMap::from([("brew:gh".into(), old)]));

        let mut fresh = tool("brew:gh", "gh");
        fresh.source = CliSource::Homebrew;
        fresh.attribution = Attribution {
            kind: AttributionKind::Inferred,
            agent: None,
            evidence: Some("brew install gh".into()),
            at_ms: None,
        };
        state.apply_scan(HashMap::from([("brew:gh".into(), fresh)]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.101.0"));
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::Inferred
        );

        // Uninstall vanishing
        state.apply_scan(HashMap::new());
        assert!(state.snapshot().tools.is_empty());
    }

    /// A transient probe failure doesn't clear a known version; a
    /// successful read overwrites as usual (freshness unchanged)
    #[test]
    fn apply_scan_preserves_version_on_transient_probe_failure() {
        let state = CliState::new(None, None);
        let mut old = tool("bin:t:t", "t");
        old.version = Some("1.14.0".into());
        state.apply_scan(HashMap::from([("bin:t:t".into(), old)]));

        // This round's scan probes fail (version=None) → keep the old
        // version
        let mut fresh = tool("bin:t:t", "t");
        fresh.version = None;
        state.apply_scan(HashMap::from([("bin:t:t".into(), fresh)]));
        assert_eq!(
            state.snapshot().tools[0].tool.version.as_deref(),
            Some("1.14.0"),
            "a probe hiccup must not knock the version back to unknown"
        );

        // Probe recovers (new value obtained) → overwrite
        let mut fresh2 = tool("bin:t:t", "t");
        fresh2.version = Some("1.15.0".into());
        state.apply_scan(HashMap::from([("bin:t:t".into(), fresh2)]));
        assert_eq!(
            state.snapshot().tools[0].tool.version.as_deref(),
            Some("1.15.0")
        );
    }

    /// After an identity-key change (a pipx→standalone classification
    /// fix), the old key's manual-layer config is claimed by the
    /// same-named real body: fills empty fields, doesn't overwrite
    /// existing ones, and is kept as-is when the uninstall is clean
    #[test]
    fn orphaned_user_config_adopted_by_same_name_tool() {
        let state = CliState::new(None, None);
        let mut old = tool("pipx:tapd-cli:tapd-cli", "tapd-cli");
        old.source = CliSource::Pipx;
        old.package = Some("tapd-cli".into());
        state.apply_scan(HashMap::from([("pipx:tapd-cli:tapd-cli".into(), old)]));
        state.set_user(
            "pipx:tapd-cli:tapd-cli",
            CliUserPatch {
                check_cmd: Some("tapd-cli self check".into()),
                update_cmd: Some("tapd-cli self update".into()),
                ..Default::default()
            },
        );

        // After the classification fix the same-named tool switched
        // identity keys, the old key vanished → config claimed by the
        // new key
        let mut fresh = tool("bin:tapd-cli:/x/.local/bin", "tapd-cli");
        fresh.path = "/x/.local/bin/tapd-cli".into();
        state.apply_scan(HashMap::from([(
            "bin:tapd-cli:/x/.local/bin".into(),
            fresh,
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        assert_eq!(
            snap.tools[0].check_cmd.as_deref(),
            Some("tapd-cli self check"),
            "old-key config follows to the new key"
        );
        assert_eq!(
            snap.tools[0].update_cmd.as_deref(),
            Some("tapd-cli self update")
        );

        // Existing fields aren't overwritten by old config (what the
        // user set later wins)
        state.set_user(
            "bin:tapd-cli:/x/.local/bin",
            CliUserPatch {
                update_cmd: Some("tapd-cli self update --yes".into()),
                ..Default::default()
            },
        );
        // Another key change (simulating another reclassification):
        // update_cmd doesn't fall back to the old value
        let mut fresh2 = tool("bin2:tapd-cli:/y", "tapd-cli");
        fresh2.path = "/y/tapd-cli".into();
        state.apply_scan(HashMap::from([("bin2:tapd-cli:/y".into(), fresh2)]));
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].update_cmd.as_deref(),
            Some("tapd-cli self update --yes")
        );

        // Everything vanishes (real uninstall) → the user-layer entry is
        // kept as-is (by now the config sits on the bin2: key after the
        // second key change); reinstalling on the same key brings the
        // config back
        state.apply_scan(HashMap::new());
        assert!(state.snapshot().tools.is_empty());
        let mut reborn = tool("bin2:tapd-cli:/y", "tapd-cli");
        reborn.path = "/y/tapd-cli".into();
        state.apply_scan(HashMap::from([("bin2:tapd-cli:/y".into(), reborn)]));
        assert!(state.snapshot().tools[0].check_cmd.is_some());
    }

    /// Matrix of the manual final layer for Agent identification:
    /// kind=agent → Manual; kind=tool → a veto (None); clear → fall
    /// back to the automatic verdict; scans (apply_scan) never rewrite
    /// manual values
    #[test]
    fn manual_kind_is_final_over_auto_detection() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.source = CliSource::Npm;
        t.package = Some("@openai/codex".into());
        t.agent_confidence = Some(AgentConfidence::Known);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), t)]));
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "automatic detection directly visible"
        );
        assert_eq!(snap.tools[0].kind, None);

        // Manually marked as Agent → Manual (final)
        state.set_user(
            "npm:@openai/codex:codex",
            CliUserPatch {
                kind: Some(CliKind::Agent),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence,
            Some(AgentConfidence::Manual)
        );
        assert_eq!(snap.tools[0].kind, Some(CliKind::Agent));

        // Manually marked as an ordinary tool → a veto (even for a list
        // member)
        state.set_user(
            "npm:@openai/codex:codex",
            CliUserPatch {
                kind: Some(CliKind::Tool),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.agent_confidence, None);
        assert_eq!(snap.tools[0].kind, Some(CliKind::Tool));

        // Manual values aren't overwritten by scans: a rescan (automatic
        // layer still Known) doesn't rewrite the Tool veto
        let mut fresh = tool("npm:@openai/codex:codex", "codex");
        fresh.source = CliSource::Npm;
        fresh.package = Some("@openai/codex".into());
        fresh.agent_confidence = Some(AgentConfidence::Known);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), fresh)]));
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence, None,
            "the manual Tool veto is final; scans cannot overturn it"
        );

        // Clearing → fall back to the automatic verdict
        state.set_user(
            "npm:@openai/codex:codex",
            CliUserPatch {
                clear_kind: Some(true),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "the automatic verdict takes over after clearing the manual mark"
        );
        assert_eq!(snap.tools[0].kind, None);
    }

    /// IPC round-trip: kind's set/clear is expressible in JSON payloads
    /// (the serde double-option trap — null is "don't touch"; clearing
    /// must go through the explicit boolean)
    #[test]
    fn user_patch_kind_json_round_trip() {
        let p: CliUserPatch = serde_json::from_str(r#"{"kind": "agent"}"#).unwrap();
        assert_eq!(p.kind, Some(CliKind::Agent));
        let p: CliUserPatch = serde_json::from_str(r#"{"kind": null}"#).unwrap();
        assert_eq!(p.kind, None, "null = don't touch (not clear)");
        let p: CliUserPatch = serde_json::from_str(r#"{"clear_kind": true}"#).unwrap();
        assert_eq!(p.clear_kind, Some(true));
        // Unknown values are rejected (not silently swallowed into None
        // — that would be "don't touch", a completely different meaning)
        assert!(serde_json::from_str::<CliUserPatch>(r#"{"kind": "robot"}"#).is_err());
    }

    /// set_meta: latest's three states + description/license keeping
    /// old values when absent + checked_at living and dying with latest;
    /// unknown keys are safe no-ops
    #[test]
    fn set_meta_latest_three_state_and_meta_keeps_old() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:a:a", "a");
        t.source = CliSource::Npm;
        t.package = Some("a".into());
        t.description = Some("old description".into());
        t.license = Some("MIT".into());
        state.apply_scan(HashMap::from([("npm:a:a".into(), t)]));

        // New version + new description found: everything written
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta {
                latest: Some("2.0.0".into()),
                description: Some("new description".into()),
                license: Some("Apache-2.0".into()),
                ..Default::default()
            },
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.0.0"));
        assert_eq!(
            snap.tools[0].tool.description.as_deref(),
            Some("new description")
        );
        assert_eq!(snap.tools[0].tool.license.as_deref(), Some("Apache-2.0"));
        assert!(snap.tools[0].tool.checked_at_ms.is_some());
        assert_eq!(snap.tools[0].status, Some(CliStatus::UpdateAvailable));

        // Found but fields missing (description/license None): version
        // written, description kept
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta {
                latest: Some("2.1.0".into()),
                description: None,
                license: None,
                ..Default::default()
            },
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.1.0"));
        assert_eq!(
            snap.tools[0].tool.description.as_deref(),
            Some("new description"),
            "a missing field doesn't clear the known description"
        );
        assert_eq!(snap.tools[0].tool.license.as_deref(), Some("Apache-2.0"));

        // Confirmed absent (404): latest becomes None (honest
        // overwrite), description still kept
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta::default(),
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest, None);
        assert!(snap.tools[0].tool.description.is_some());
    }

    /// Agent-identification merge matrix (identification = built-in list
    /// plus manual marking): a fresh list hit (Known) overwrites the old
    /// value; with fresh None an old Known is kept; an old Sniffed (a
    /// legacy sniffing verdict) hit by fresh None downgrades to None and
    /// heals itself out
    #[test]
    fn apply_scan_agent_confidence_merge_matrix() {
        let mk = |confidence: Option<AgentConfidence>| {
            let mut t = tool("npm:askdev:askdev", "askdev");
            t.source = CliSource::Npm;
            t.package = Some("askdev".into());
            t.agent_confidence = confidence;
            t
        };

        // fresh Known overwrites old Sniffed: the package later entered
        // the built-in list, and list evidence has the say
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([(
            "npm:askdev:askdev".into(),
            mk(Some(AgentConfidence::Sniffed)),
        )]));
        state.apply_scan(HashMap::from([(
            "npm:askdev:askdev".into(),
            mk(Some(AgentConfidence::Known)),
        )]));
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "a fresh list hit overwrites the old value"
        );

        // fresh None + old Known: kept (identification = the list; an
        // old verdict isn't a sniffing product, not knocked back)
        state.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "an old Known is unaffected by fresh None"
        );

        // fresh None + old Sniffed: downgraded to None — the scan
        // pipeline no longer produces Sniffed, and legacy cache entries
        // clear out via this self-healing downgrade on the first scan
        let state2 = CliState::new(None, None);
        state2.apply_scan(HashMap::from([(
            "npm:askdev:askdev".into(),
            mk(Some(AgentConfidence::Sniffed)),
        )]));
        assert_eq!(
            state2.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Sniffed),
            "legacy entries still render from cache before the rescan"
        );
        state2.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        assert_eq!(
            state2.snapshot().tools[0].tool.agent_confidence,
            None,
            "legacy Sniffed downgrades with the first scan, not squatting in the Agent manifest"
        );

        // fresh None + old None: stays None
        let state3 = CliState::new(None, None);
        state3.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        state3.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        assert_eq!(state3.snapshot().tools[0].tool.agent_confidence, None);
    }

    /// Agent-metadata merge semantics: **overwritten directly every
    /// round** — login states rotate and MCP mounts change at any time;
    /// keeping old = lying with stale facts (deliberately the opposite
    /// of code_signed's keep-old semantics; the prober is in
    /// agent_meta.rs). fresh None overwrites too: a probe failure
    /// showing "unknown" (unrendered) is more honest than showing the
    /// old value
    #[test]
    fn apply_scan_agent_meta_overwrites_each_round() {
        let mut old = tool("npm:@openai/codex:codex", "codex");
        old.package = Some("@openai/codex".into());
        old.agent_confidence = Some(AgentConfidence::Known);
        old.login_state = Some(true);
        old.mcp_servers = Some(vec!["noterm".into(), "exa".into()]);
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), old)]));

        // A new probe round: login state flipped + mounts cleared →
        // overwritten directly
        let mut fresh = tool("npm:@openai/codex:codex", "codex");
        fresh.package = Some("@openai/codex".into());
        fresh.agent_confidence = Some(AgentConfidence::Known);
        fresh.login_state = Some(false);
        fresh.mcp_servers = Some(vec![]);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), fresh)]));
        let t = &state.snapshot().tools[0].tool;
        assert_eq!(
            t.login_state,
            Some(false),
            "login-state flip overwrites directly"
        );
        assert_eq!(
            t.mcp_servers,
            Some(vec![]),
            "the honest empty state overwrites the old list"
        );

        // Probe failure (None, e.g. config files deleted) overwrites
        // too: no old value left masquerading as fact
        let mut fresh2 = tool("npm:@openai/codex:codex", "codex");
        fresh2.package = Some("@openai/codex".into());
        fresh2.agent_confidence = Some(AgentConfidence::Known);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), fresh2)]));
        let t = &state.snapshot().tools[0].tool;
        assert_eq!(t.login_state, None);
        assert_eq!(t.mcp_servers, None);
    }

    /// Deserialization compatibility + self-healing chain for old caches
    /// holding the legacy "sniffed" confidence (the sniffing layer was
    /// deleted): Sniffed entries in old cli-cache.json must load
    /// (deleting the variant would break old archives), render normally
    /// before the rescan, and downgrade out on the first scan (no list
    /// hit in fresh) — no migration needed
    #[test]
    fn legacy_cache_with_sniffed_confidence_loads_and_self_heals() {
        let dir = std::env::temp_dir().join(format!("nt-cli-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("cache.json");
        std::fs::write(
            &cache,
            r#"{
                "version": 1,
                "tools": [{
                    "key": "npm:askdev:askdev", "name": "askdev", "path": "/opt/homebrew/bin/askdev",
                    "source": "npm", "package": "askdev", "version": "0.3.2",
                    "agent_confidence": "sniffed",
                    "attribution": {"kind": "unknown"}
                }]
            }"#,
        )
        .unwrap();
        let state = CliState::new(Some(cache), None);
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Sniffed),
            "the legacy Sniffed in old archives deserializes without breaking"
        );

        // First rescan (tool still present, but no list hit) → the
        // legacy verdict downgrades out
        let mut fresh = tool("npm:askdev:askdev", "askdev");
        fresh.source = CliSource::Npm;
        fresh.package = Some("askdev".into());
        fresh.version = Some("0.3.2".into());
        state.apply_scan(HashMap::from([("npm:askdev:askdev".into(), fresh)]));
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            None,
            "legacy false positives self-heal with the first scan"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// serde old-cache compatibility: cli-cache.json / cli-user.json
    /// without the new fields (agent_confidence/file_size/code_signed/
    /// login_state/mcp_servers/description/license/kind) deserialize
    /// without breaking, all new fields None (regression lock for
    /// additive growth)
    #[test]
    fn old_store_json_without_new_fields_loads() {
        let cache: store::CliCacheFile = serde_json::from_str(
            r#"{
                "version": 1,
                "tools": [{
                    "key": "brew:gh:gh", "name": "gh", "path": "/opt/homebrew/bin/gh",
                    "source": "homebrew", "package": "gh", "version": "2.97.0",
                    "attribution": {"kind": "unknown"}
                }]
            }"#,
        )
        .unwrap();
        let t = &cache.tools[0];
        assert_eq!(t.agent_confidence, None);
        assert_eq!(t.file_size, None);
        assert_eq!(t.code_signed, None);
        assert_eq!(t.login_state, None);
        assert_eq!(t.mcp_servers, None);
        assert_eq!(t.description, None);
        assert_eq!(t.license, None);
        assert_eq!(t.version_history, None);
        assert_eq!(t.used_by, None);

        let user: store::CliUserFile = serde_json::from_str(
            r#"{"version": 1, "entries": {"brew:gh:gh": {"note": "x", "pinned": true}}}"#,
        )
        .unwrap();
        assert_eq!(user.entries["brew:gh:gh"].kind, None);
    }

    /// Version-history semantics lock: overwritten with set_meta (same
    /// batch as latest — written when found, None on 404), kept by
    /// apply_scan (a query product written by the server; the scan
    /// doesn't produce it and a rescan must not wipe it)
    #[test]
    fn version_history_overwrites_on_check_and_survives_rescan() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:a:a", "a");
        t.source = CliSource::Npm;
        t.package = Some("a".into());
        state.apply_scan(HashMap::from([("npm:a:a".into(), t)]));

        // Check found something: history written together with latest
        let hist = vec![
            VersionPoint {
                version: "2.0.0".into(),
                iso_time: "2026-09-20T00:00:00.000Z".into(),
            },
            VersionPoint {
                version: "1.0.0".into(),
                iso_time: "2026-01-01T00:00:00.000Z".into(),
            },
        ];
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta {
                latest: Some("2.0.0".into()),
                history: Some(hist.clone()),
                ..Default::default()
            },
        )]));
        assert_eq!(state.snapshot().tools[0].tool.version_history, Some(hist));

        // Rescan (fresh has no history): kept — a rescan must not wipe
        // the queried history
        let mut fresh = tool("npm:a:a", "a");
        fresh.source = CliSource::Npm;
        fresh.package = Some("a".into());
        state.apply_scan(HashMap::from([("npm:a:a".into(), fresh)]));
        assert!(
            state.snapshot().tools[0].tool.version_history.is_some(),
            "apply_scan keeps the old value"
        );

        // 404 (confirmed absent): latest and history both become None
        // (same batch, same source of truth)
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta::default(),
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest, None);
        assert_eq!(snap.tools[0].tool.version_history, None);
    }

    /// serde old-cache compatibility: cli-cache.json whose
    /// version_history entries still carry a summary field (archives
    /// predating the summary-feature removal) deserializes without
    /// breaking, the field ignored (unknown fields are skipped by
    /// default — deleting the archive is not a prerequisite for
    /// upgrading)
    #[test]
    fn old_history_with_summary_field_loads() {
        let cache: store::CliCacheFile = serde_json::from_str(
            r#"{
                "version": 1,
                "tools": [{
                    "key": "npm:a:a", "name": "a", "path": "/opt/homebrew/bin/a",
                    "source": "npm", "package": "a", "version": "1.0.0",
                    "version_history": [
                        {"version": "2.0.0", "iso_time": "2026-09-20T00:00:00.000Z", "summary": "legacy summary"}
                    ],
                    "attribution": {"kind": "unknown"}
                }]
            }"#,
        )
        .unwrap();
        let hist = cache.tools[0].version_history.as_ref().unwrap();
        assert_eq!(
            hist[0].version, "2.0.0",
            "old-archive entries load as usual"
        );
    }

    /// Engine-side mounting semantics of the Tools×Projects dependency
    /// index: used_by is mounted by dep_index onto fresh and enters the
    /// table via apply_scan (recomputed and overwritten each round, not
    /// kept); the project side's project_tools goes out with the
    /// snapshot, broadcasting only on change
    #[test]
    fn dep_index_mounts_used_by_and_project_tools() {
        let state = CliState::new(None, None);
        let mut npm = tool("npm:esbuild:esbuild", "esbuild");
        npm.source = CliSource::Npm;
        npm.package = Some("esbuild".into());
        let mut cargo_t = tool("cargo:ripgrep:rg", "rg");
        cargo_t.source = CliSource::Cargo;
        cargo_t.package = Some("ripgrep".into());
        let mut fresh = HashMap::from([
            ("npm:esbuild:esbuild".into(), npm.clone()),
            ("cargo:ripgrep:rg".into(), cargo_t.clone()),
        ]);
        let projects = vec![
            (
                "p1".to_string(),
                "Frontend Project".to_string(),
                "/x/p1".to_string(),
            ),
            (
                "p2".to_string(),
                "Rust Project".to_string(),
                "/x/p2".to_string(),
            ),
        ];
        // Simulate run_cli_scan's wiring order: attach →
        // set_project_tools → apply_scan
        let local = dep_index::attach(&mut fresh, &projects);
        state.set_project_tools(local);
        state.apply_scan(fresh);

        let snap = state.snapshot();
        let esbuild = snap
            .tools
            .iter()
            .find(|e| e.tool.name == "esbuild")
            .unwrap();
        assert_eq!(esbuild.tool.used_by, None, "None when no project uses it");

        // With project-index hits: two-way mounting (tool-side used_by +
        // project-side project_tools)
        let mut fresh2 = HashMap::from([
            ("npm:esbuild:esbuild".into(), npm),
            ("cargo:ripgrep:rg".into(), cargo_t),
        ]);
        let index = HashMap::from([
            (
                "esbuild".to_string(),
                vec![("p1".to_string(), "Frontend Project".to_string())],
            ),
            (
                "ripgrep".to_string(),
                vec![("p2".to_string(), "Rust Project".to_string())],
            ),
        ]);
        dep_index::mount_used_by(&mut fresh2, &index);
        let local = dep_index::project_tools(&fresh2, &projects, &index);
        let seq0 = snap.seq;
        state.set_project_tools(local.clone());
        let seq1 = state.snapshot().seq;
        assert!(seq1 > seq0, "a project_tools change must broadcast");
        state.apply_scan(fresh2);

        let snap = state.snapshot();
        let esbuild = snap
            .tools
            .iter()
            .find(|e| e.tool.name == "esbuild")
            .unwrap();
        assert_eq!(
            esbuild.tool.used_by.as_deref(),
            Some(
                &[UsedByProject::Project {
                    id: "p1".into(),
                    name: "Frontend Project".into()
                }][..]
            ),
            "used_by is mounted on the tool (id is the jump key + name is display-only)"
        );
        let rg = snap.tools.iter().find(|e| e.tool.name == "rg").unwrap();
        assert_eq!(
            rg.tool.used_by.as_deref(),
            Some(
                &[UsedByProject::Project {
                    id: "p2".into(),
                    name: "Rust Project".into()
                }][..]
            )
        );
        assert_eq!(snap.project_tools.len(), 2);
        let p1 = snap
            .project_tools
            .iter()
            .find(|p| p.project_id == "p1")
            .unwrap();
        assert_eq!(p1.project_name, "Frontend Project");
        assert_eq!(
            p1.tools,
            vec![("npm:esbuild:esbuild".to_string(), "esbuild".to_string())]
        );

        // Next round the project no longer uses it (index emptied):
        // overwritten wholesale back to None, not kept
        let mut fresh3 = HashMap::from([("npm:esbuild:esbuild".into(), {
            let mut t = tool("npm:esbuild:esbuild", "esbuild");
            t.source = CliSource::Npm;
            t.package = Some("esbuild".into());
            t
        })]);
        let local = dep_index::attach(&mut fresh3, &[]);
        state.set_project_tools(local);
        state.apply_scan(fresh3);
        let snap = state.snapshot();
        let esbuild = snap
            .tools
            .iter()
            .find(|e| e.tool.name == "esbuild")
            .unwrap();
        assert_eq!(
            esbuild.tool.used_by, None,
            "overwritten wholesale, not kept"
        );
        assert!(snap.project_tools.is_empty());

        // Idempotent: writing the same value again doesn't broadcast
        let seq = state.snapshot().seq;
        state.set_project_tools(Vec::new());
        assert_eq!(state.snapshot().seq, seq);
    }
}
