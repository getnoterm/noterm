//! Agent metadata probing: login state + MCP mount list.
//!
//! **Pure local file reads** (std::fs + serde_json parsing), zero
//! subprocesses, zero network — the probe targets the config/credential
//! files each agent writes to the home directory, independent of install
//! shape (npm-installed `@anthropic-ai/claude-code` and the curl|sh bare
//! bin `claude` read and write the same `~/.claude.json` — every identity
//! shape of the same agent in the list shares one adapter, see the
//! mapping in [`super::agent::meta_kind`]).
//!
//! Adapters (the big 3 + the bootstrap channel):
//! - **Claude Code**: logged in when `~/.claude/.credentials.json`
//!   exists; **a missing file does not mean logged out** — credentials
//!   may also live in the macOS Keychain (Claude Code's dual channel);
//!   unobtainable means None = unknown (honesty principle, no guessing).
//!   MCP list = the key names of the top-level `mcpServers` object in
//!   `~/.claude.json`.
//! - **Codex**: logged in when `~/.codex/auth.json` exists and is a
//!   non-empty object (present but empty object = an explicit logged-out
//!   state); MCP list = the `[mcp_servers.<name>]` section headers in
//!   `~/.codex/config.toml` — hand-written minimal TOML parsing
//!   (line-by-line section-header scan), **no toml crate** (keeping
//!   engine dependencies lean); limitation: inline tables
//!   (`mcp_servers.x = {...}`) and array tables (`[[mcp_servers.x]]`)
//!   are not covered (Codex official docs only use the section-header
//!   form — acceptable).
//! - **Gemini CLI**: logged in when `~/.gemini/oauth_creds.json` exists;
//!   MCP list = the `mcpServers` keys of `~/.gemini/settings.json`.
//! - **Bootstrap channel (the 4th path, covering everything else)**: the
//!   above lists **containing an entry named `noterm`** = that agent is
//!   connected to NoTerm — this is the MCP server we mount ourselves, so
//!   we are the authoritative data point, dependent on no third-party
//!   config format's parse completeness. The frontend shows an
//!   "integrated with NoTerm" badge on that row based on this.
//!
//! Semantic conventions (honesty principle, UI-RULES §4/§6):
//! - Missing file = the field is None (the unknown is left dignified, not
//!   rendered, and "not checked"-style prompt copy is forbidden);
//!   `Some(vec![])` = config read but no mounts (honest empty state).
//! - **Each probe round overwrites directly** (login states rotate and
//!   MCP mounts change at any time — the opposite of codesign's keep-old
//!   semantics: a signature targets an immutable binary file, config
//!   targets session state that changes at will; old values have no
//!   retention value).

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use super::CliTool;
use super::agent;

/// Metadata adapter (list entry → dispatch key for home-directory config
/// probing; the mapping table is [`super::agent::meta_kind`]). pub: the
/// missing-detection verdict ([`detect_missing`]) flows through
/// `CliState::apply_scan_missing` into apply_scan's third branch
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentMetaKind {
    ClaudeCode,
    Codex,
    GeminiCli,
}

/// Probe result for one agent (field semantics match the same-named
/// fields of [`CliTool`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentMeta {
    pub login_state: Option<bool>,
    pub mcp_servers: Option<Vec<String>>,
}

/// The two probe points of one adapter (all pure fs reads; `home` = the
/// user's home directory)
pub(crate) fn probe(kind: AgentMetaKind, home: &Path) -> AgentMeta {
    match kind {
        AgentMetaKind::ClaudeCode => AgentMeta {
            login_state: file_exists(&home.join(".claude/.credentials.json")),
            mcp_servers: json_mcp_names(&home.join(".claude.json")),
        },
        AgentMetaKind::Codex => AgentMeta {
            login_state: codex_login(&home.join(".codex/auth.json")),
            mcp_servers: toml_mcp_names(&home.join(".codex/config.toml")),
        },
        AgentMetaKind::GeminiCli => AgentMeta {
            login_state: file_exists(&home.join(".gemini/oauth_creds.json")),
            mcp_servers: json_mcp_names(&home.join(".gemini/settings.json")),
        },
    }
}

/// Metadata backfill at the tail of the scan pipeline (run_cli_scan):
/// runs only for entries with a value in agent_confidence (other tools
/// have no home-directory config worth probing — saves IO); one adapter
/// reads its config files once (multiple coexisting installs of the same
/// agent — npm/brew/standalone — share the verdict). Pure fs reads are
/// packed into spawn_blocking (matching the scan pipeline's existing
/// style — don't hog shared runtime threads).
pub(crate) async fn enrich(tools: &mut HashMap<String, CliTool>) {
    let home = std::env::var("HOME").unwrap_or_default();
    // Exit when HOME is missing/empty instead of treating an empty string
    // as root — probe paths relative to the CWD only produce garbage reads
    if home.is_empty() {
        return;
    }
    enrich_with_home(tools, Path::new(&home)).await;
}

/// Parameterizable core of [`enrich`] (home lets tests inject a temp
/// directory)
async fn enrich_with_home(tools: &mut HashMap<String, CliTool>, home: &Path) {
    // Deduplicated collection of adapters needing probes (HashMap
    // iteration order is random; order doesn't matter)
    let mut kinds: Vec<AgentMetaKind> = Vec::new();
    for t in tools.values() {
        if t.agent_confidence.is_some()
            && let Some(kind) = agent::meta_kind(&t.name, t.package.as_deref())
            && !kinds.contains(&kind)
        {
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        return;
    }
    let home = home.to_path_buf(); // the spawn_blocking closure needs 'static
    let metas = tokio::task::spawn_blocking(move || {
        kinds
            .into_iter()
            .map(|k| (k, probe(k, &home)))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default(); // on panic, a lossless fallback: no field written (None = unknown)
    // Overwrite directly each round (see the module header): probe values
    // are written unconditionally; None overwrites too
    for t in tools.values_mut() {
        if t.agent_confidence.is_none() {
            continue;
        }
        let Some(kind) = agent::meta_kind(&t.name, t.package.as_deref()) else {
            continue;
        };
        if let Some((_, meta)) = metas.iter().find(|(k, _)| *k == kind) {
            t.login_state = meta.login_state;
            t.mcp_servers = meta.mcp_servers.clone();
        }
    }
}

/// Home-directory config evidence (any of the adapter's known config
/// points present counts — file present = the user didn't fully clean
/// up; content correctness is not examined, presence being the simplest
/// and least error-prone signal). The "config still there" half of
/// missing detection: conversely, all config gone = the user cleaned up
/// thoroughly = a real uninstall, and absence goes down the normal
/// deletion path.
pub(crate) fn config_present(kind: AgentMetaKind, home: &Path) -> bool {
    let rels: &[&str] = match kind {
        AgentMetaKind::ClaudeCode => &[".claude.json", ".claude/.credentials.json"],
        AgentMetaKind::Codex => &[".codex/auth.json", ".codex/config.toml"],
        AgentMetaKind::GeminiCli => &[".gemini/settings.json", ".gemini/oauth_creds.json"],
    };
    rels.iter()
        .any(|rel| std::fs::metadata(home.join(rel)).is_ok())
}

/// Known-agent missing detection: an adapter kind whose home-directory
/// config evidence is present, which had entries in the previous cached
/// round, but which has none in this fresh round → that agent is missing
/// (the CLI is gone but the config remains). Returns the set of missing
/// kinds for [`super::CliState::apply_scan_missing`] to keep the old
/// entries and flag them at the merge layer. The verdict looks at the
/// kind as a whole: if any install shape of the kind is still present
/// this round, it is not missing — a vanished single shape is its own
/// real uninstall. Pure fs existence reads (at most 6 stats), no parsing
/// cost. No verdict when HOME is missing/empty (probing relative to the
/// CWD only produces garbage reads).
pub(crate) fn detect_missing(
    prev: &HashMap<String, CliTool>,
    fresh: &HashMap<String, CliTool>,
    home: &Path,
) -> Vec<AgentMetaKind> {
    if home.as_os_str().is_empty() {
        return Vec::new();
    }
    // Verdict candidates: adapter kinds registered last round, minus the
    // kinds scanned this round
    let fresh_kinds: Vec<AgentMetaKind> = fresh
        .values()
        .filter_map(|t| agent::meta_kind(&t.name, t.package.as_deref()))
        .collect();
    let mut candidates: Vec<AgentMetaKind> = Vec::new();
    for t in prev.values() {
        let Some(kind) = agent::meta_kind(&t.name, t.package.as_deref()) else {
            continue;
        };
        if !fresh_kinds.contains(&kind) && !candidates.contains(&kind) {
            candidates.push(kind);
        }
    }
    // Missing only when config evidence is present; config gone too = a
    // real uninstall, no verdict (honest boundary)
    candidates.retain(|k| config_present(*k, home));
    candidates
}

/// Credential file exists = Some(true); missing = None (**not
/// Some(false)** — the credentials may live outside files, e.g. the
/// Keychain; declaring logged-out would be lying)
fn file_exists(path: &Path) -> Option<bool> {
    std::fs::metadata(path).ok().map(|_| true)
}

/// Read the key names of a JSON file's top-level `mcpServers` object
/// (shared by Claude Code / Gemini CLI). None = file missing/unreadable/
/// unparseable (unknown); `Some(vec![])` = file present but no
/// `mcpServers` key (config read, nothing mounted)
fn json_mcp_names(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let names = value
        .get("mcpServers")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    Some(names)
}

/// Codex login state: auth.json present and a non-empty object →
/// Some(true); present but empty object / non-object → Some(false) (an
/// explicit logged-out state); missing/unreadable/unparseable → None
fn codex_login(path: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    Some(value.as_object().is_some_and(|m| !m.is_empty()))
}

/// Hand-written minimal TOML section-header parsing: scan line by line
/// for `[mcp_servers.<name>]` and extract `<name>` (Codex official docs
/// use only the section-header form for MCP config). Limitations per the
/// module header: inline/array tables unrecognized (the `[[…]]` double
/// brackets are naturally excluded by the bare `[` prefix match); quoted
/// key names unrecognized (server names are in practice bare identifiers).
/// `Some(vec![])` = file present but no mcp_servers section (nothing
/// mounted)
fn toml_mcp_names(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut names = Vec::new();
    for line in text.lines() {
        // Inline comments are irrelevant to section names (bare keys
        // contain no #; # starts a comment in TOML)
        let l = line.split('#').next().unwrap_or("").trim();
        let Some(inner) = l
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .map(str::trim)
        else {
            continue;
        };
        let Some(name) = inner.strip_prefix("mcp_servers.") else {
            continue;
        };
        // Subtables (mcp_servers.x.y) and empty names are not standalone
        // servers
        if !name.is_empty() && !name.contains('.') {
            names.push(name.to_string());
        }
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Per-test temp home directory (tag distinguishes parallel cases)
    fn temp_home(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nt-agent-meta-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &std::path::PathBuf, content: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    /// Test base: remaining fields for missing-detection entries
    /// (detect_missing only looks at name/package)
    fn mk_min_fields() -> CliTool {
        CliTool {
            key: String::new(),
            name: String::new(),
            path: String::new(),
            source: crate::cli::CliSource::Unknown,
            package: None,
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
            cli_missing: false,
            attribution: crate::cli::Attribution::unknown(),
        }
    }

    /// Claude Code: credential file present = logged in; mcpServers key
    /// names enter the list
    #[test]
    fn claude_code_probe() {
        let home = temp_home("claude");
        // Empty home directory: all unknown (credentials may be in the
        // Keychain — no logged-out verdict)
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.login_state, None);
        assert_eq!(meta.mcp_servers, None);

        // Logged in + mounted (including the noterm bootstrap shape)
        write(&home.join(".claude/.credentials.json"), "{}");
        write(
            &home.join(".claude.json"),
            r#"{"other": 1, "mcpServers": {"noterm": {"command": "noterm"}, "exa": {}}}"#,
        );
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.login_state, Some(true));
        let mut names = meta.mcp_servers.clone().unwrap();
        names.sort();
        assert_eq!(names, vec!["exa".to_string(), "noterm".to_string()]);

        // Config present but no mcpServers key: honest empty state
        // (config read, nothing mounted)
        write(&home.join(".claude.json"), r#"{"other": 1}"#);
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Codex: auth.json non-empty object = logged in, empty object =
    /// logged out, missing = unknown; TOML section-header list (inline
    /// tables/array tables/comments not admitted by mistake)
    #[test]
    fn codex_probe() {
        let home = temp_home("codex");
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.login_state, None, "auth.json missing = unknown");
        assert_eq!(meta.mcp_servers, None);

        write(
            &home.join(".codex/auth.json"),
            r#"{"OPENAI_API_KEY": "sk-…"}"#,
        );
        write(
            &home.join(".codex/config.toml"),
            r#"
model = "gpt-5"
# [mcp_servers.commented_out]
[mcp_servers.noterm]
command = "noterm"

[mcp_servers.exa]
command = "exa-mcp"
# Inline table form is intentionally uncovered: mcp_servers.inline = { command = "x" }
[[mcp_servers.array_form]]
"#,
        );
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.login_state, Some(true));
        let mut names = meta.mcp_servers.clone().unwrap();
        names.sort();
        assert_eq!(names, vec!["exa".to_string(), "noterm".to_string()]);

        // Logged out (empty object) + no mcp_servers section (honest
        // empty state)
        write(&home.join(".codex/auth.json"), "{}");
        write(&home.join(".codex/config.toml"), "model = \"gpt-5\"\n");
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.login_state, Some(false));
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Subtable shapes (mcp_servers.x.y) are not standalone servers;
    /// sections without the mcp_servers prefix (profiles etc.) are not
    /// admitted
    #[test]
    fn codex_toml_ignores_subtables_and_other_sections() {
        let home = temp_home("codex-toml");
        write(
            &home.join(".codex/config.toml"),
            r#"
[profiles.default]
model = "o4-mini"

[mcp_servers.noterm.env]
KEY = "v"
"#,
        );
        let meta = probe(AgentMetaKind::Codex, &home);
        // mcp_servers.noterm.env is a subtable: noterm's own section
        // header is absent → empty list
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Gemini CLI: oauth_creds.json present = logged in; mcpServers key
    /// names of settings.json
    #[test]
    fn gemini_probe() {
        let home = temp_home("gemini");
        let meta = probe(AgentMetaKind::GeminiCli, &home);
        assert_eq!(meta.login_state, None);
        assert_eq!(meta.mcp_servers, None);

        write(&home.join(".gemini/oauth_creds.json"), "{}");
        write(
            &home.join(".gemini/settings.json"),
            r#"{"theme": "dark", "mcpServers": {"noterm": {}}}"#,
        );
        let meta = probe(AgentMetaKind::GeminiCli, &home);
        assert_eq!(meta.login_state, Some(true));
        assert_eq!(meta.mcp_servers, Some(vec!["noterm".to_string()]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Corrupt archives (unparseable JSON) = unknown None, no guessing
    #[test]
    fn unparseable_files_stay_unknown() {
        let home = temp_home("badjson");
        write(&home.join(".claude.json"), "{ not json");
        write(&home.join(".codex/config.toml"), ""); // empty file: no sections → Some([])
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.mcp_servers, None, "parse failure is not guessed at");
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// enrich: backfills only entries identified as Agents; multiple
    /// entries of the same agent's adapter share the verdict; unadapted
    /// Agents (in the list but with no config format to probe) and
    /// ordinary tools are untouched
    #[tokio::test]
    async fn enrich_fills_agent_entries_only() {
        use crate::cli::{AgentConfidence, Attribution, CliSource};
        let home = temp_home("enrich");
        write(
            &home.join(".codex/auth.json"),
            r#"{"OPENAI_API_KEY": "sk-…"}"#,
        );
        write(
            &home.join(".codex/config.toml"),
            // Section header with trailing space: enters the list after
            // trim (hardening lock — a space in the list would break the
            // noterm bootstrap's exact matching)
            "[mcp_servers.noterm ]\ncommand = \"noterm\"\n[mcp_servers.gh]\n",
        );
        let mk =
            |key: &str, name: &str, package: Option<&str>, conf: Option<AgentConfidence>| CliTool {
                key: key.into(),
                name: name.into(),
                path: format!("/bin/{name}"),
                source: CliSource::Npm,
                package: package.map(str::to_string),
                bins: None,
                version: None,
                latest: None,
                checked_at_ms: None,
                repository: None,
                install_cmd: None,
                cask: false,
                installed_at_ms: None,
                agent_confidence: conf,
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
            };
        let mut tools = HashMap::from([
            // npm-shape Codex (list hit + adapter hit)
            (
                "npm:@openai/codex:codex".to_string(),
                mk(
                    "npm:@openai/codex:codex",
                    "codex",
                    Some("@openai/codex"),
                    Some(AgentConfidence::Known),
                ),
            ),
            // Standalone-install Codex (bare bin; same adapter shares
            // the verdict)
            (
                "bin:codex:/x/.local/bin".to_string(),
                mk(
                    "bin:codex:/x/.local/bin",
                    "codex",
                    None,
                    Some(AgentConfidence::Known),
                ),
            ),
            // Agent in the list but without an adapter (kimi): fields
            // stay None
            (
                "npm:@moonshot-ai/kimi-code:kimi".to_string(),
                mk(
                    "npm:@moonshot-ai/kimi-code:kimi",
                    "kimi",
                    Some("@moonshot-ai/kimi-code"),
                    Some(AgentConfidence::Known),
                ),
            ),
            // Ordinary tool (not an Agent): no probing
            (
                "npm:ripgrep:rg".to_string(),
                mk("npm:ripgrep:rg", "rg", Some("ripgrep"), None),
            ),
        ]);
        enrich_with_home(&mut tools, &home).await;
        let codex = &tools["npm:@openai/codex:codex"];
        assert_eq!(codex.login_state, Some(true));
        // noterm with a trailing space (trim hardening) + the second
        // server also enters the list
        assert_eq!(
            codex.mcp_servers,
            Some(vec!["noterm".to_string(), "gh".to_string()])
        );
        let codex_bin = &tools["bin:codex:/x/.local/bin"];
        assert_eq!(
            codex_bin.login_state,
            Some(true),
            "same-agent adapter shares the verdict"
        );
        let kimi = &tools["npm:@moonshot-ai/kimi-code:kimi"];
        assert_eq!(
            kimi.login_state, None,
            "in the list but unadapted: no guessing"
        );
        assert_eq!(kimi.mcp_servers, None);
        let rg = &tools["npm:ripgrep:rg"];
        assert_eq!(rg.login_state, None, "non-Agent is not probed");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Missing detection: home-directory config evidence present + no
    /// entries of that kind this round → missing. Neither condition
    /// alone triggers it: scanned this round (another install shape is
    /// alive) → no verdict; config cleaned up (thorough cleanup = real
    /// uninstall) → no verdict; list members without a config adapter
    /// (kimi etc.) are never flagged — absence goes down the normal
    /// deletion path, unchanged.
    #[test]
    fn detect_missing_needs_config_evidence_and_full_absence() {
        let home = temp_home("detect-missing");
        write(
            &home.join(".codex/auth.json"),
            r#"{"OPENAI_API_KEY": "sk"}"#,
        );
        write(&home.join(".claude.json"), r#"{"mcpServers": {}}"#);
        let mk_entry = |key: &str, name: &str, package: Option<&str>| CliTool {
            key: key.into(),
            name: name.into(),
            path: format!("/bin/{name}"),
            source: crate::cli::CliSource::Npm,
            package: package.map(str::to_string),
            ..mk_min_fields()
        };
        let codex_prev = HashMap::from([(
            "npm:@openai/codex:codex".to_string(),
            mk_entry("npm:@openai/codex:codex", "codex", Some("@openai/codex")),
        )]);
        let no_fresh: HashMap<String, CliTool> = HashMap::new();

        // Config present + not scanned this round → missing (codex and
        // claude each map to their own adapter)
        assert_eq!(
            detect_missing(&codex_prev, &no_fresh, &home),
            vec![AgentMetaKind::Codex]
        );
        let claude_prev = HashMap::from([(
            "npm:@anthropic-ai/claude-code:claude".to_string(),
            mk_entry(
                "npm:@anthropic-ai/claude-code:claude",
                "claude",
                Some("@anthropic-ai/claude-code"),
            ),
        )]);
        assert_eq!(
            detect_missing(&claude_prev, &no_fresh, &home),
            vec![AgentMetaKind::ClaudeCode]
        );

        // An entry of the same kind scanned this round (standalone
        // install alive) → not missing
        let fresh = HashMap::from([(
            "bin:codex:/usr/local/bin".to_string(),
            mk_entry("bin:codex:/usr/local/bin", "codex", None),
        )]);
        assert!(detect_missing(&codex_prev, &fresh, &home).is_empty());

        // Config cleaned (empty home) → no verdict (real-uninstall
        // semantics unchanged)
        let empty_home = temp_home("detect-missing-empty");
        assert!(detect_missing(&codex_prev, &no_fresh, &empty_home).is_empty());
        let _ = std::fs::remove_dir_all(&empty_home);

        // List member without an adapter: absence is just absence, no
        // missing verdict
        let kimi_prev = HashMap::from([(
            "npm:@moonshot-ai/kimi-code:kimi".to_string(),
            mk_entry(
                "npm:@moonshot-ai/kimi-code:kimi",
                "kimi",
                Some("@moonshot-ai/kimi-code"),
            ),
        )]);
        assert!(detect_missing(&kimi_prev, &no_fresh, &home).is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Config evidence matrix: any of each adapter's known config points
    /// present counts (auth/config, settings/credentials can each testify
    /// alone)
    #[test]
    fn config_evidence_any_known_path_suffices() {
        let cases: &[(&str, AgentMetaKind, &str)] = &[
            ("codex-auth", AgentMetaKind::Codex, ".codex/auth.json"),
            ("codex-toml", AgentMetaKind::Codex, ".codex/config.toml"),
            ("claude-json", AgentMetaKind::ClaudeCode, ".claude.json"),
            (
                "claude-cred",
                AgentMetaKind::ClaudeCode,
                ".claude/.credentials.json",
            ),
            (
                "gemini-settings",
                AgentMetaKind::GeminiCli,
                ".gemini/settings.json",
            ),
            (
                "gemini-creds",
                AgentMetaKind::GeminiCli,
                ".gemini/oauth_creds.json",
            ),
        ];
        for (tag, kind, rel) in cases {
            let home = temp_home(tag);
            assert!(
                !config_present(*kind, &home),
                "{tag}: empty home should have no config evidence"
            );
            write(&home.join(rel), "{}");
            assert!(
                config_present(*kind, &home),
                "{tag}: {rel} present should testify"
            );
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    /// Overwrite-each-round semantics on the backfill side: entries with
    /// stale values are unconditionally overwritten by fresh probe
    /// results (login state changes — keeping the old value would lie;
    /// the apply_scan merge semantics are locked separately by mod.rs
    /// tests)
    #[tokio::test]
    async fn enrich_overwrites_stale_values() {
        use crate::cli::{AgentConfidence, Attribution, CliSource};
        let home = temp_home("enrich-overwrite");
        // Previous round: logged in + noterm mounted; this round: config
        // wiped (logged out + nothing mounted)
        write(&home.join(".codex/auth.json"), "{}");
        write(&home.join(".codex/config.toml"), "\n");
        let stale = CliTool {
            login_state: Some(true),
            mcp_servers: Some(vec!["noterm".to_string()]),
            ..mk_codex()
        };
        let mut tools = HashMap::from([("npm:@openai/codex:codex".to_string(), stale)]);
        enrich_with_home(&mut tools, &home).await;
        let t = &tools["npm:@openai/codex:codex"];
        assert_eq!(
            t.login_state,
            Some(false),
            "login-state flip overwrites directly"
        );
        assert_eq!(
            t.mcp_servers,
            Some(vec![]),
            "mount cleanup overwrites directly"
        );
        let _ = std::fs::remove_dir_all(&home);

        fn mk_codex() -> CliTool {
            CliTool {
                key: "npm:@openai/codex:codex".into(),
                name: "codex".into(),
                path: "/bin/codex".into(),
                source: CliSource::Npm,
                package: Some("@openai/codex".into()),
                bins: None,
                version: None,
                latest: None,
                checked_at_ms: None,
                repository: None,
                install_cmd: None,
                cask: false,
                installed_at_ms: None,
                agent_confidence: Some(AgentConfidence::Known),
                file_size: None,
                code_signed: None,
                description: None,
                license: None,
                version_history: None,
                used_by: None,
                cli_missing: false,
                attribution: Attribution::unknown(),
                login_state: None,
                mcp_servers: None,
            }
        }
    }
}
