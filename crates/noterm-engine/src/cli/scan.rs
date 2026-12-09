//! CLI manifest scanning: PATH discovery, source attribution, version
//! enrichment, install times, and forensic-evidence wiring.
//! (Last-used times were removed — Spotlight probing yields no data on
//! most machines, insufficient to justify display.)
//!
//! The manifest's value is "what the user deliberately installed", not a
//! dump of every executable on the machine — three noise-reduction
//! layers (established after user feedback that "hundreds of packages
//! would baffle anyone"):
//! 1. System directories (/usr/bin, /bin etc.) and runtime/SDK
//!    directories (SDKMAN, rustup, pyenv, mise/volta shims, flutter,
//!    Android SDK…) are not scanned — the latter are parts of language
//!    runtimes, and a single SDK directory carries hundreds of
//!    binaries;
//! 2. Homebrew admits only formulas with `installed_on_request` (reads
//!    INSTALL_RECEIPT.json, zero subprocesses) — formulas pulled in as
//!    dependencies don't enter the manifest; the brew dependency tree
//!    is the biggest noise source;
//! 3. npm/cargo/pnpm/bun global bins share directories (or neighbors)
//!    with runtime-bundled binaries: npm admits only bins hit by the
//!    global manifest (node/npm/corepack and their name-borrowing shims
//!    filtered out), cargo only those hit by `cargo install --list`
//!    (rustup shims filtered out), pnpm/bun by symlink-target
//!    attribution (`.pnpm` virtual store / `install/global` directory).
//!
//! Evidence strength for source attribution (completed after the
//! "install source decoupled from version source" decision): symlink
//! target > package-manager manifest > directory prefix. Public
//! catch-alls like `~/.local/bin` and `/usr/local/bin` always look at
//! the symlink first (pipx venv / pnpm store / bun global); only what
//! that can't identify falls to Standalone — directory prefixes are the
//! weakest evidence and no longer settle anything.
//!
//! Beyond PATH there is one more lane: the npx cache (`~/.npm/_npx`) —
//! when a service is launched via `npx pkg`, the version facts live in
//! the cache's package.json (a bare npx call keeps using the cache
//! without following new versions, npm/cli#700), collected as the npm
//! family's fourth evidence source; when a package exists both in the
//! npm global manifest and the npx cache, only the true-global entry
//! stays (see the dedup notes in npx_cache_tools).
//!
//! Versions are obtained in two layers:
//! 1. **Package-manager metadata first** (brew linkage / npm manifest /
//!    cargo list / pnpm symlink / pipx metadata / go buildinfo, zero or
//!    one subprocess);
//! 2. Tools without metadata (standalone installs, brew's own binaries,
//!    etc.) **are probed with `--version`/`-V`**. Probing was once
//!    disabled wholesale after the jconsole incident (a GUI launcher
//!    got spawned + the timeout left orphans), then reinstated —
//!    "version unknown" robs everyday tools of upgrade judgment, a
//!    worse outcome than the risk of controlled probing. The incident's
//!    three causes each gained a hardening guard: accidental GUI launch
//!    → probe subprocesses get headless injected (Java-family launchers
//!    throw instead of opening windows); orphan processes → 2s timeout +
//!    process-group kill (see run_child: kill_on_drop only reaches the
//!    direct child; grandchildren of wrapper scripts rely on killpg);
//!    attack surface → only entries without metadata are probed
//!    (SDKMAN and other runtime directories are excluded wholesale
//!    anyway). The residual risk (executing `--version` on user-placed
//!    binaries) was consciously accepted.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::agent;
use super::attribution::{self, Evidence, HistoryHit, NpmLogHit};
use super::{AgentConfidence, Attribution, CliSource, CliTool};

/// Discovery result (facts, before attribution merging)
#[derive(Debug, Clone)]
pub struct RawTool {
    pub name: String,
    pub path: String,
    pub source: CliSource,
    pub package: Option<String>,
    /// Other command names of the same package (filled during
    /// aggregation; the primary command is name, not listed here)
    pub bins: Option<Vec<String>>,
    pub version: Option<String>,
    /// birthtime (epoch ms)
    pub installed_at_ms: Option<u64>,
    /// Forensic attribution (None = no evidence)
    pub attribution: Option<Attribution>,
    /// Source repository inferred from curl|sh attribution (the version
    /// tracking channel; see attribution.rs)
    pub repository: Option<String>,
    /// Raw install command captured by attribution (for the copy-style
    /// upgrade suggestion)
    pub install_cmd: Option<String>,
    /// Homebrew cask (identified via Caskroom symlinks; see
    /// CliTool::cask)
    pub cask: bool,
    /// Agent identification verdict (filled at the detect stage: only
    /// the built-in list Known; dependency sniffing has been deleted)
    pub agent_confidence: Option<AgentConfidence>,
    /// File size of standalone-installed tools (bytes; picked up by
    /// discover's fs metadata in passing)
    pub file_size: Option<u64>,
    /// Code signature of standalone-installed tools (filled at the
    /// codesign probe stage; None = undeterminable/unprobed)
    pub code_signed: Option<bool>,
}

/// System directory prefixes: binaries in these directories are part of
/// the OS, not "CLIs the user installed"
const SYSTEM_DIR_PREFIXES: &[&str] = &[
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/System",
    "/Library/Apple",
];

/// Runtime/SDK directory signatures: binaries in these directories are
/// parts of language runtimes, version managers, or development SDKs
/// (SDKMAN's java tool family, rustup toolchains, flutter's bundled
/// tools… a single directory is hundreds) — not standalone tools the
/// user installed; the whole directory is skipped. npm global bin and
/// cargo bin are exempt — they share directories with runtime-bundled
/// binaries, filtered per file by discover against package-manager
/// metadata. `.nvm` isn't listed either: nvm's node bin directory is the
/// npm global bin, going through the same metadata filtering.
const RUNTIME_DIR_PATTERNS: &[&str] = &[
    "/.sdkman/",
    "/.rustup/",
    "/.pyenv/",
    "/.rbenv/",
    "/.rvm/",
    "/.jenv/",
    "/.gvm/",
    "/.volta/",
    "/.nodenv/",
    "/.asdf/",
    "/.local/share/mise/",
    "/.ghcup/",
    "/.opam/",
    // The whole ~/.cache (XDG_CACHE_HOME semantics): no user-installed
    // CLIs live in caches — corepack's node-gyp-bin and every package
    // manager's internal caches live here, and they'd duplicate real
    // sources (the npx cache etc.), so the whole directory is excluded
    "/.cache/",
    "/flutter/bin",
    "/platform-tools",
    "/Android/sdk",
    "/android-sdk",
    "/Library/Developer/",
    "/Library/Java/",
    "/Applications/",
    // Laravel Herd's managed PHP toolchain (~/Library/Application
    // Support/Herd/bin): part of the app's self-managed runtime, the
    // whole directory excluded
    "/Application Support/Herd/",
];

/// Project-local dependency directory signatures: bins that `npm
/// install`/virtualenvs land **inside a concrete project**
/// (node_modules/.bin's playwright, tools in .venv/bin…) — not global
/// CLIs the user installed; they belong to the project domain (planned
/// separately) and never enter the global manifest
const PROJECT_DEP_DIR_PATTERNS: &[&str] = &["/node_modules/", "/.venv/", "/venv/"];

fn is_project_dep_dir(dir: &str) -> bool {
    PROJECT_DEP_DIR_PATTERNS.iter().any(|p| dir.contains(p))
}

/// Other apps' data-area directories: anything under
/// `$HOME/Library/Application Support/`, `$HOME/Library/Containers/`,
/// `$HOME/Library/Group Containers/` matches (pure lexical prefix
/// check, no fs access; Path::starts_with compares by component, so
/// `/Users/x` can't fake out a `/Users/x-y` prefix). Note the whole
/// `~/Library` must **not** be blanket-excluded — pnpm's default
/// PNPM_HOME is `~/Library/pnpm`, a perfectly normal CLI directory.
fn is_other_app_data_dir(dir: &Path, home: &Path) -> bool {
    [
        "Library/Application Support",
        "Library/Containers",
        "Library/Group Containers",
    ]
    .iter()
    .any(|rel| dir.starts_with(home.join(rel)))
}

/// Whether the directory matches a runtime/SDK signature (with the
/// directory-level exemption for npm/cargo global bins)
fn is_runtime_dir(dir: &str, npm_bin_dir: Option<&Path>, cargo_bin: &Path) -> bool {
    if npm_bin_dir.is_some_and(|p| p == Path::new(dir)) || Path::new(dir) == cargo_bin {
        return false;
    }
    RUNTIME_DIR_PATTERNS.iter().any(|p| dir.contains(p))
}

/// Identity key: `{source}:{package or canonical name}:{bin name}`.
/// Standalone binaries without a package name use their directory to
/// avoid same-name collisions. Not an absolute path — switching Node
/// major versions under nvm migrates the whole bin path, and a path key
/// would orphan every manual annotation (confirmed on a real machine).
pub fn identity_key(source: CliSource, package: Option<&str>, name: &str, path: &str) -> String {
    match package {
        Some(p) => format!("{}:{}:{}", source.tag(), p, name),
        None if matches!(source, CliSource::Standalone | CliSource::Unknown) => {
            let dir = Path::new(path)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            format!("{}:{}:{}", source.tag(), name, dir)
        }
        None => format!("{}:{}:{}", source.tag(), name, name),
    }
}

/// Key of an Agent-reported pending-claim stub (adopted by name+package
/// once the scan finds the real body)
pub fn stub_key(name: &str, package: Option<&str>) -> String {
    format!("pending:{}:{}", name, package.unwrap_or(""))
}

/// One full scan: discovery → metadata enrichment → timestamps →
/// forensic attribution → Agent identification → standalone-tool
/// forensics (signatures). Read-only over the filesystem and local
/// subprocesses throughout; no network.
/// `signed_known`: identity keys that already have a signature verdict
/// and an **unchanged file size** → byte size (passed in by the engine;
/// skips re-probing — codesign is a subprocess not worth rerunning in
/// full every round; once a standalone tool self-upgrades and swaps the
/// binary, the size changes, invalidating the skip and forcing a
/// re-probe — the old verdict no longer matches the new binary).
pub async fn full_scan(
    shell_path: &str,
    signed_known: &std::collections::HashMap<String, u64>,
) -> HashMap<String, CliTool> {
    let home = std::env::var("HOME").unwrap_or_default();
    let cargo_bin = std::env::var("CARGO_HOME")
        .map(|h| PathBuf::from(h).join("bin"))
        .unwrap_or_else(|_| PathBuf::from(&home).join(".cargo/bin"));

    // Subprocess stage for the metadata manifests (package-manager CLIs;
    // failures degrade to None/empty maps)
    let npm_root = npm_global_root(shell_path).await;
    let npm_bin_dir = npm_root.as_deref().and_then(npm_bin_dir_of);
    let cargo_map = cargo_installed_map(shell_path).await;

    // PATH walk + npm global manifest + npx cache: a synchronous fs big
    // read (per-entry metadata/read_link on PATH directories,
    // per-package package.json under the npm global root, per-hash
    // manifests under _npx), same discipline as the buildinfo/forensics
    // below — packed into one spawn_blocking so we don't hog shared
    // runtime threads; a panic falls back losslessly
    let shell = shell_path.to_string();
    let home_scan = home.clone();
    let (raw, npx_extra, npm_map, cargo_map) = tokio::task::spawn_blocking(move || {
        // Collect the npm global manifest first: npx cache collection
        // needs it to dedup against "package names already claimed by
        // the true global"
        let npm_map = read_npm_global_map(npm_root.as_deref().unwrap_or(Path::new("")));
        let raw = discover(
            &shell,
            npm_bin_dir.as_deref(),
            &npm_map,
            &cargo_bin,
            &cargo_map,
            &home_scan,
        );
        (
            raw,
            npx_cache_tools(&home_scan, &npm_map),
            npm_map,
            cargo_map,
        )
    })
    .await
    .unwrap_or_else(|_| (Vec::new(), Vec::new(), HashMap::new(), HashMap::new()));
    // The fourth lane beyond PATH: the npx cache (the version-fact
    // source for services launched via npx)
    let mut raw = raw;
    raw.extend(npx_extra);
    // Metadata enrichment: npm/cargo package names and versions matched
    // onto bins
    for t in &mut raw {
        match t.source {
            CliSource::Npm => {
                if let Some(entry) = npm_map.get(&t.name) {
                    t.package = Some(entry.package.clone());
                    if t.version.is_none() {
                        t.version = Some(entry.version.clone());
                    }
                }
            }
            CliSource::Cargo => {
                if let Some((pkg, ver)) = cargo_map.get(&t.name) {
                    t.package = Some(pkg.clone());
                    if t.version.is_none() {
                        t.version = Some(ver.clone());
                    }
                }
            }
            _ => {}
        }
    }

    // Go tools: `go version -m` reads the embedded module/version (more
    // accurate than --version probing, and the module path plugs
    // straight into GitHost version tracking)
    enrich_go_tools(&mut raw, shell_path).await;

    // buildinfo repository enrichment (a synchronous big read over
    // 60MB-class binaries, put in spawn_blocking; only paths cross the
    // boundary — the manifest itself never enters the closure, so a
    // panic falls back losslessly)
    {
        let targets: Vec<usize> = raw
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.repository.is_none()
                    && matches!(t.source, CliSource::Standalone | CliSource::Unknown)
                    && !t.path.is_empty()
            })
            .map(|(i, _)| i)
            .collect();
        let paths: Vec<String> = targets.iter().map(|&i| raw[i].path.clone()).collect();
        let n = paths.len();
        let repos = tokio::task::spawn_blocking(move || {
            paths
                .iter()
                .map(|p| read_go_buildinfo_module(p).and_then(|m| go_module_repo(&m)))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_else(|_| vec![None; n]);
        for (i, repo) in targets.into_iter().zip(repos) {
            if let Some(url) = repo {
                raw[i].repository = Some(url);
            }
        }
    }

    // Forensic attribution (a synchronous fs big read — history can be
    // tens of MB, npm logs up to 200 files — in spawn_blocking so we
    // don't hog shared runtime threads)
    let (history, npm_logs) = tokio::task::spawn_blocking(move || {
        let history = history_hits(&home);
        let logs = npm_log_hits(&home);
        (history, logs)
    })
    .await
    .unwrap_or_else(|_| (Vec::new(), Vec::new()));
    for t in &mut raw {
        t.attribution = forensics(t, &history, &npm_logs);
    }
    // Repository attribution for curl|sh script installs: the command
    // names no target bin, so pairing relies on "repository tail
    // containing the bin name + birthtime time window" (conservative:
    // only fills standalone/unknown tools that have no attribution at
    // all yet)
    for t in &mut raw {
        if t.attribution.is_none()
            && matches!(t.source, CliSource::Standalone | CliSource::Unknown)
            && let Some(hit) = history.iter().find(|h| script_matches_tool(h, t))
        {
            t.attribution = Some(attribution::merge(
                Attribution::unknown(),
                Evidence::History {
                    command: hit.command.clone(),
                    at_ms: hit.at_ms,
                },
            ));
            t.repository = hit.script_repo.clone();
            t.install_cmd = Some(hit.command.clone());
        }
    }

    // Aggregate per package: multi-bin formulas/packages (ffmpeg →
    // ffmpeg/ffprobe/…) merge into one entry with the other command
    // names in bins — per-bin enumeration would flood the manifest (one
    // root cause of 136 entries on a real machine)
    let mut raw = aggregate_packages(raw);

    // Version probing: tools without metadata (standalone installs,
    // brew's own binaries etc.) run `--version`/`-V` (triple protection
    // per probe_version); those with metadata (brew/npm/cargo) aren't
    // probed. Re-probed every scan round — these tools' versions can
    // only come from probing, so a rescan is the refresh
    probe_missing_versions(&mut raw, shell_path).await;

    // Agent identification (pure functions, see agent.rs): the built-in
    // list only (Known); the manual layer's kind overrides finally at
    // snapshot merge, never passing through here (dependency sniffing
    // has been deleted). The list also carries verified official
    // repositories (known_repo): standalone-installed Agents thereby
    // gain a version-check source automatically (written to the
    // automatic-layer repository; the manual layer's repo_url overrides
    // finally) — it doesn't overwrite repositories obtained from
    // install-script forensics (machine evidence is closer to this
    // machine's facts than the product's list)
    for t in &mut raw {
        t.agent_confidence = agent::detect(&t.name, t.package.as_deref());
        if t.repository.is_none() {
            t.repository = agent::known_repo(&t.name, t.package.as_deref()).map(String::from);
        }
    }

    // Code signatures of standalone-installed tools (only those without
    // package-manager metadata; identity keys with existing verdicts
    // aren't re-probed — signed_known is passed in by the engine)
    probe_standalone_signatures(&mut raw, signed_known).await;

    raw.into_iter()
        .map(|t| {
            let key = identity_key(t.source, t.package.as_deref(), &t.name, &t.path);
            let attribution = t.attribution.clone().unwrap_or_else(Attribution::unknown);
            (
                key.clone(),
                CliTool {
                    key,
                    name: t.name,
                    path: t.path,
                    source: t.source,
                    package: t.package,
                    bins: t.bins,
                    version: t.version,
                    latest: None,
                    checked_at_ms: None,
                    repository: t.repository,
                    install_cmd: t.install_cmd,
                    cask: t.cask,
                    installed_at_ms: t.installed_at_ms,
                    agent_confidence: t.agent_confidence,
                    file_size: t.file_size,
                    code_signed: t.code_signed,
                    // Agent metadata (login_state/mcp_servers) isn't
                    // produced here: the pipeline tail backfills it via
                    // agent_meta::enrich (called by run_cli_scan)
                    login_state: None,
                    mcp_servers: None,
                    description: None,
                    license: None,
                    // Version history (a server query product) and
                    // used_by (dep_index mounting) are likewise not scan
                    // products: the former is kept old, the latter is
                    // mounted onto fresh by run_cli_scan's dep_index
                    // wiring
                    version_history: None,
                    used_by: None,
                    // The missing flag is written only in apply_scan's
                    // missing branch: pipeline products are
                    // "on-disk facts" and are always the normal state
                    cli_missing: false,
                    attribution,
                },
            )
        })
        .collect()
}

/// Pairing of a script-install hit with a tool: the repository tail
/// contains the bin name (tapd-cli ← tapd), and the install time window
/// matches (the same tolerance as history_matches_birthtime). Names too
/// short (<2 chars) match too loosely and are rejected — better fewer
/// attributions than wrong ones.
fn script_matches_tool(hit: &HistoryHit, tool: &RawTool) -> bool {
    let Some(repo) = &hit.script_repo else {
        return false;
    };
    let Some((_, repo_id)) = super::parse_repo_url(repo) else {
        return false;
    };
    let last = repo_id.rsplit('/').next().unwrap_or("");
    tool.name.len() >= 2
        && last.to_lowercase().contains(&tool.name.to_lowercase())
        && attribution::history_matches_birthtime(hit.at_ms, tool.installed_at_ms)
}

/// PATH directory scan (synchronous, pure fs). With the same name
/// appearing in several places, the earlier PATH order wins.
/// npm_map/cargo_map filter runtime-bundled binaries sharing the
/// directory (see the module header); when a map is unavailable (the
/// toolchain is missing/failed), no per-directory filtering happens and
/// everything is admitted as a fallback.
fn discover(
    path_env: &str,
    npm_bin_dir: Option<&Path>,
    npm_map: &HashMap<String, NpmGlobalEntry>,
    cargo_bin: &Path,
    cargo_map: &HashMap<String, (String, String)>,
    home: &str,
) -> Vec<RawTool> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in path_env.split(':').filter(|d| !d.is_empty()) {
        let dir_path = PathBuf::from(dir);
        let dir_str = dir;
        if SYSTEM_DIR_PREFIXES.iter().any(|p| dir_str.starts_with(p)) {
            continue;
        }
        // TCC "app data" gating (macOS 15+, stricter on 26): host apps
        // stuff their own bins into ~/Library/{Application Support,
        // Containers, Group Containers}/ (e.g. Laravel Herd's
        // ~/Library/Application Support/Herd/bin on the user's PATH);
        // enumerating these directories with read_dir triggers the
        // ""NoTerm" wants to access data from other apps" system dialog
        // — once per launch — and the privacy story is unacceptable.
        // A hit skips the whole directory (before read_dir, zero fs
        // access): host-app-integrated CLIs don't enter the manifest —
        // they're part of the host's runtime, same rationale as
        // RUNTIME_DIR_PATTERNS' Herd entry; this catches every host of
        // the same kind
        if is_other_app_data_dir(&dir_path, Path::new(home)) {
            continue;
        }
        if is_runtime_dir(dir_str, npm_bin_dir, cargo_bin) || is_project_dep_dir(dir_str) {
            continue;
        }
        // npm global bin: shares the directory with node's bundled
        // binaries (node/npm/npx), filtered by the global manifest —
        // only manifest hits were installed via `npm i -g`
        let is_npm_bin = npm_bin_dir.is_some_and(|p| p == Path::new(dir_str))
            || dir_str.contains("/.nvm/versions/node/");
        let is_cargo_bin = Path::new(dir_str) == cargo_bin;
        let Ok(entries) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || !seen.insert(format!("{dir}/{name}")) {
                continue;
            }
            let full = entry.path();
            let Ok(meta) = std::fs::metadata(&full) else {
                continue;
            };
            if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
            let installed_at_ms = meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            let path_str = full.to_string_lossy().to_string();

            // The symlink target is resolved once and consumed in three
            // places: brew Cellar, pnpm/bun virtual stores, pipx venv
            // (link targets carry package-name and version clues, an
            // order of magnitude stronger than directory prefixes)
            let link_target = std::fs::read_link(&full).ok().map(|link| {
                let resolved = if link.is_absolute() {
                    link
                } else {
                    dir_path.join(link)
                };
                resolved.to_string_lossy().to_string()
            });

            // brew: the symlink points into Cellar, and the link target
            // carries the formula and version; formulas pulled in as
            // dependencies (installed_on_request=false) don't enter the
            // manifest
            if let Some(resolved) = &link_target
                && let Some((formula, version)) = parse_cellar_path(resolved)
            {
                if brew_explicitly_installed(resolved) {
                    out.push(RawTool {
                        name: name.clone(),
                        path: path_str,
                        source: CliSource::Homebrew,
                        package: Some(formula),
                        bins: None,
                        version: Some(version),
                        installed_at_ms,
                        attribution: None,
                        repository: None,
                        install_cmd: None,
                        cask: false,
                        agent_confidence: None,
                        file_size: None,
                        code_signed: None,
                    });
                }
                continue;
            }

            // brew cask: the symlink points into Caskroom (`brew install
            // --cask`). Casks don't participate in the formula
            // dependency tree (always explicit user actions) — all
            // admitted, no receipt needed; version queries go to the
            // cask API, upgrade commands carry --cask (driven by the
            // cask flag)
            if let Some(resolved) = &link_target
                && let Some((token, version)) = parse_caskroom_path(resolved)
            {
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Homebrew,
                    package: Some(token),
                    bins: None,
                    version: Some(version),
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: true,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // pnpm global bin: the symlink points into
            // global/.pnpm/<pkg>@<ver>/… (shims can land in PATH
            // directories outside PNPM_HOME, so attribution goes by
            // target, not by directory guessing)
            if let Some(resolved) = &link_target
                && let Some((pkg, ver)) = parse_pnpm_link(resolved)
            {
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Pnpm,
                    package: Some(pkg),
                    bins: None,
                    version: Some(ver),
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: false,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // bun global bin: the symlink points into
            // install/global/node_modules/<pkg>/…
            if let Some(resolved) = &link_target
                && let Some(pkg) = parse_bun_link(resolved)
            {
                // The package directory's package.json: read the version
                // (dependency sniffing has been deleted)
                let version = bun_package_meta(resolved);
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Bun,
                    package: Some(pkg),
                    bins: None,
                    version,
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: false,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // pipx: the symlink points into a pipx venv (default
            // ~/.local/bin, but PIPX_BIN_DIR can move it); the version
            // is read from the venv's pipx_metadata.json
            if let Some(resolved) = &link_target
                && let Some(venv_dir) = pipx_venv_dir(resolved)
            {
                let (pkg, ver) = pipx_venv_meta(&venv_dir);
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Pipx,
                    package: pkg,
                    bins: None,
                    version: ver,
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: false,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // rustup shims in cargo bin (the toolchain proper:
            // rustc/rustup/cargo etc.) aren't user `cargo install`
            // products: only install-manifest hits are admitted
            if is_cargo_bin && !cargo_map.is_empty() {
                if let Some((pkg, ver)) = cargo_map.get(&name) {
                    out.push(RawTool {
                        name: name.clone(),
                        path: path_str,
                        source: CliSource::Cargo,
                        package: Some(pkg.clone()),
                        bins: None,
                        version: Some(ver.clone()),
                        installed_at_ms,
                        attribution: None,
                        repository: None,
                        install_cmd: None,
                        cask: false,
                        agent_confidence: None,
                        file_size: None,
                        code_signed: None,
                    });
                }
                continue;
            }

            // npm global bin: admitted only on manifest hit (node/npm/
            // npx/corepack aren't in the manifest)
            if is_npm_bin && !npm_map.is_empty() {
                if let Some(entry) = npm_map.get(&name) {
                    out.push(RawTool {
                        name: name.clone(),
                        path: path_str,
                        source: CliSource::Npm,
                        package: Some(entry.package.clone()),
                        bins: None,
                        version: Some(entry.version.clone()),
                        installed_at_ms,
                        attribution: None,
                        repository: None,
                        install_cmd: None,
                        cask: false,
                        agent_confidence: None,
                        file_size: None,
                        code_signed: None,
                    });
                }
                continue;
            }

            let source = classify_dir(dir_str, npm_bin_dir, cargo_bin, home);
            // Standalone installs (no package-manager metadata) pick up
            // the file size in passing — the fs metadata is already at
            // hand; code signatures are subprocesses, run in the probe
            // stage
            let file_size = match source {
                CliSource::Standalone | CliSource::Unknown => Some(meta.len()),
                _ => None,
            };
            out.push(RawTool {
                name: name.clone(),
                path: path_str,
                source,
                package: None,
                bins: None,
                version: None,
                installed_at_ms,
                attribution: None,
                repository: None,
                install_cmd: None,
                cask: false,
                agent_confidence: None,
                file_size,
                code_signed: None,
            });
        }
    }
    out
}

/// Homebrew install-receipt verdict: `installed_on_request=false`
/// means the formula was pulled in as a dependency of others (brew
/// dependency trees routinely span hundreds of formulas), not installed
/// by a user-typed install. Missing receipt/field admits
/// conservatively — better one extra entry than wrongly hiding a user
/// tool.
fn brew_explicitly_installed(resolved: &str) -> bool {
    let parts: Vec<&str> = resolved.split('/').collect();
    let Some(i) = parts.iter().position(|p| *p == "Cellar") else {
        return true;
    };
    if parts.len() < i + 3 {
        return true;
    }
    let receipt = format!("{}/INSTALL_RECEIPT.json", parts[..i + 3].join("/"));
    match std::fs::read_to_string(&receipt) {
        Ok(json) => serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|v| v["installed_on_request"].as_bool())
            .unwrap_or(true),
        Err(_) => true,
    }
}

/// `/opt/homebrew/Cellar/gh/2.97.0/bin/gh` → ("gh", "2.97.0")
fn parse_cellar_path(resolved: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = resolved.split('/').collect();
    let i = parts.iter().position(|p| *p == "Cellar")?;
    let formula = parts.get(i + 1)?;
    let version = parts.get(i + 2)?;
    if formula.is_empty() || version.is_empty() {
        return None;
    }
    Some((formula.to_string(), version.to_string()))
}

/// `/opt/homebrew/Caskroom/flutter/3.47.2/flutter/bin/flutter` →
/// ("flutter", "3.47.2"). The cask version segment may contain a
/// comma-repack suffix (real musescore case `4.7.2.260525085,4.7.2`);
/// the main segment before the comma is taken — normalized the same way
/// as the cask API's version field, so comparisons mean something.
fn parse_caskroom_path(resolved: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = resolved.split('/').collect();
    let i = parts.iter().position(|p| *p == "Caskroom")?;
    let token = parts.get(i + 1)?;
    let raw_version = parts.get(i + 2)?;
    if token.is_empty() || raw_version.is_empty() {
        return None;
    }
    let version = raw_version.split(',').next().unwrap_or(raw_version);
    Some((token.to_string(), version.to_string()))
}

/// pnpm global bin symlink target:
/// `~/Library/pnpm/global/5/.pnpm/<name>@<ver>/node_modules/<pkg>/…` →
/// (package name, version). Scoped packages are encoded in the .pnpm
/// directory name as `_@scope+pkg@ver` (v11's relocation of the global
/// directory doesn't matter — matching goes by the `.pnpm/<seg>@<ver>`
/// signature, independent of the concrete nesting level).
fn parse_pnpm_link(resolved: &str) -> Option<(String, String)> {
    let idx = resolved.find("/.pnpm/")? + "/.pnpm/".len();
    let seg = resolved[idx..].split('/').next()?;
    // The version is what follows the last '@' (package names may
    // contain @, and so do scoped encoded names)
    let at = seg.rfind('@')?;
    let (raw_name, ver) = seg.split_at(at);
    let ver = &ver[1..];
    if raw_name.is_empty() || ver.is_empty() || !ver.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let name = match raw_name.strip_prefix('_') {
        // `_@scope+pkg` → `@scope/pkg`
        Some(s) => s.replace('+', "/"),
        None => raw_name.to_string(),
    };
    Some((name, ver.to_string()))
}

/// bun global bin symlink target:
/// `~/.bun/install/global/node_modules/<pkg>/…` → package name. Scoped
/// packages follow the node_modules two-segment convention
/// (@scope/pkg).
fn parse_bun_link(resolved: &str) -> Option<String> {
    let marker = "/install/global/node_modules/";
    let idx = resolved.find(marker)? + marker.len();
    let segs: Vec<&str> = resolved[idx..].split('/').collect();
    let first = segs.first()?;
    if first.is_empty() {
        return None;
    }
    if first.starts_with('@') && segs.len() >= 2 {
        Some(format!("{}/{}", first, segs[1]))
    } else {
        Some((*first).to_string())
    }
}

/// The package.json in the bun package directory (the symlink target
/// stripped down to the package level): reads the local version
fn bun_package_meta(resolved: &str) -> Option<String> {
    let pkg = parse_bun_link(resolved)?;
    let marker = "/install/global/node_modules/";
    let idx = resolved.find(marker)?;
    let dir = Path::new(&resolved[..idx + marker.len()]).join(&pkg);
    read_package_json_meta(&dir)
}

/// The version field of `<dir>/package.json`. Read/parse failure =
/// None; a manifest read where the version field is missing is likewise
/// just "version unknown" (the decoupling semantics are preserved: a
/// missing field and a failed read are different things; the caller
/// keeps the old value on None)
fn read_package_json_meta(dir: &Path) -> Option<String> {
    let json = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let v = serde_json::from_str::<serde_json::Value>(&json).ok()?;
    v["version"].as_str().map(str::to_string)
}

/// pipx venv symlink target → the venv directory (the whole
/// `…/pipx/venvs/<name>` segment)
fn pipx_venv_dir(resolved: &str) -> Option<String> {
    let marker = "/pipx/venvs/";
    let idx = resolved.find(marker)? + marker.len();
    let venv = resolved[idx..].split('/').next()?;
    if venv.is_empty() {
        return None;
    }
    Some(format!("{}/{}", &resolved[..idx - 1], venv))
}

/// The venv's pipx_metadata.json: (main_package name, version). Older
/// pipx without this file yields (None, None) — the source identity
/// still holds (the symlink points into the venv); only the package
/// name/version are missing.
fn pipx_venv_meta(venv_dir: &str) -> (Option<String>, Option<String>) {
    let Ok(json) = std::fs::read_to_string(format!("{venv_dir}/pipx_metadata.json")) else {
        return (None, None);
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
        return (None, None);
    };
    let main = &v["main_package"];
    (
        main["package"].as_str().map(str::to_string),
        main["package_version"].as_str().map(str::to_string),
    )
}

/// The main-module line of `go version -m <bin>` output:
/// `mod\tgithub.com/o/r\tv1.2.3\th1:…` (tab-separated fields, the
/// first column is the key) → (module, version). Go 1.13+ binaries all
/// embed buildinfo — one subprocess yields both the version and the
/// repository of a `go install` tool (including the module path →
/// GitHost version tracking).
fn parse_go_version_m(text: &str) -> Option<(String, String)> {
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 && parts[0] == "mod" {
            let version = parts[2].trim_start_matches('v');
            if !parts[1].is_empty() && !version.is_empty() {
                return Some((parts[1].to_string(), version.to_string()));
            }
        }
    }
    None
}

/// go module path → repository URL (stripping the `/vN` major-version
/// suffix). Only git-hosting domains are accepted: vanity paths like
/// `golang.org/x/…` aren't git servers, ls-remote finds nothing, and
/// recovering a URL would only manufacture false hope stuck at "not
/// checked" forever — no hard guessing. Intranet GitLabs (any host with
/// a `gitlab.` prefix, e.g. gitlab.alibaba-inc.com) are real git
/// services, but the repository root's segment count varies (nested
/// groups) — truncating to the first two segments (group/project), the
/// most common shape; a wrong truncation only makes ls-remote miss
/// (None), no side effects.
fn go_module_repo(module: &str) -> Option<String> {
    let mut m = module;
    if let Some((head, tail)) = m.rsplit_once('/')
        && let Some(digits) = tail.strip_prefix('v')
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        m = head;
    }
    let mut segs: Vec<&str> = m.split('/').collect();
    let host = *segs.first()?;
    let known = matches!(
        host,
        "github.com" | "cnb.cool" | "gitlab.com" | "gitee.com" | "bitbucket.org" | "codeberg.org"
    );
    let internal_gitlab = host.starts_with("gitlab.");
    if !known && !internal_gitlab {
        return None;
    }
    // Nested groups are common on intranet GitLabs, and module paths
    // often carry in-repo subdirectories (real case:
    // gitlab.alibaba-inc.com/group/repo/server/cmd/pas) — truncate to
    // host + two segments (group/project is GitLab's most common
    // repository shape)
    if internal_gitlab {
        segs.truncate(3);
    }
    let url = format!("https://{}", segs.join("/"));
    super::parse_repo_url(&url).map(|_| url)
}

/// Pure-fs read of a Go binary's embedded buildinfo main-module path
/// (no dependency on the `go` command — user machines often lack go,
/// Agent-installed Go tools aren't in ~/go/bin either, so the
/// `go version -m` channel is out of reach at both ends; buildinfo is
/// plain text the linker writes into rodata — find the magic and parse,
/// zero subprocesses).
/// Streaming chunked scan: stop at the first magic hit (usually within
/// the first few chunks), and the whole file never resides in memory
/// (large Go tools run to tens of MB; reading it all just to find a
/// 14-byte marker is wasteful); one magic-length overlap is kept at the
/// chunk tail so hits spanning chunk boundaries aren't missed.
fn read_go_buildinfo_module(path: &str) -> Option<String> {
    use std::io::Read as _;
    const MAGIC: &[u8] = b"\xff Go buildinf:";
    let mut f = std::fs::File::open(path).ok()?;
    let mut chunk = vec![0u8; 64 * 1024];
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let n = f.read(&mut chunk).ok()?;
        if n == 0 {
            return None; // EOF without a hit
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(hit) = buf.windows(MAGIC.len()).position(|w| w == MAGIC) {
            // After the hit, read at most 1KB more (the module path may
            // cross the chunk tail; after the magic comes a binary
            // header — pointers/flags containing NUL, then
            // `path\n<module>\nmod…`)
            let after = hit + MAGIC.len();
            while buf.len() < after + 1024 {
                let n = f.read(&mut chunk).ok()?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let window = &buf[after..(after + 1024).min(buf.len())];
            // Scan tokens for "path"; the first non-empty token after
            // it is the main-module path
            let mut tokens = window
                .split(|&b| b == 0 || b == b'\n')
                .filter(|t| !t.is_empty());
            while let Some(tok) = tokens.next() {
                if tok == b"path" {
                    return tokens
                        .next()
                        .map(|t| String::from_utf8_lossy(t).trim().to_string())
                        .filter(|t| !t.is_empty());
                }
            }
            return None;
        }
        // No hit: keep only the chunk-tail overlap (a magic spanning
        // chunks still matches next round), discard the rest
        let keep = MAGIC.len() - 1;
        let split_at = buf.len().saturating_sub(keep);
        buf.drain(..split_at);
    }
}

/// Go tool enrichment: `go version -m` reads the embedded module and
/// version (when present, no `--version` probing needed)
async fn enrich_go_tools(raw: &mut [RawTool], shell_path: &str) {
    let targets: Vec<usize> = raw
        .iter()
        .enumerate()
        .filter(|(_, t)| t.source == CliSource::Go && !t.path.is_empty())
        .map(|(i, _)| i)
        .collect();
    for i in targets {
        let path = raw[i].path.clone();
        let Some(out) = run_capture("go", &["version", "-m", &path], shell_path, 4).await else {
            continue;
        };
        if let Some((module, version)) = parse_go_version_m(&out) {
            // A `go install` "package name" is the module path (the
            // pkg.go.dev index key)
            raw[i].package = Some(module.clone());
            if raw[i].version.is_none() {
                raw[i].version = Some(version);
            }
            if raw[i].repository.is_none() {
                raw[i].repository = go_module_repo(&module);
            }
        }
    }
}

/// npx cache manifest: the dependencies of `~/.npm/_npx/<hash>/
/// package.json` declare that invocation's target packages; the actual
/// versions live in node_modules. Multiple hash directories of the same
/// package (npx pulled different versions over time) resolve to the
/// newest directory. These aren't on PATH — a bare npx call forever
/// uses the cached copy (npm/cli#700), so the "current version" facts
/// live in the cache's package.json.
/// `npm_map` (the npm global manifest, collected before npx this
/// round) is used for dedup: cache entries whose package name is
/// already claimed by the npm global aren't collected (when the true
/// global and the npx cache both hold a package, only the true-global
/// entry stays — real-machine case: mysql-mcp-server with a dual
/// identity; scoped names must match by exact equality to count as the
/// same package).
fn npx_cache_tools(home: &str, npm_map: &HashMap<String, NpmGlobalEntry>) -> Vec<RawTool> {
    let global_packages: std::collections::HashSet<&str> =
        npm_map.values().map(|e| e.package.as_str()).collect();
    let root = PathBuf::from(format!("{home}/.npm/_npx"));
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    // hash directories in reverse mtime order: same package takes the
    // newest cache
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_dir() {
                return None;
            }
            Some((meta.modified().ok()?, e.path()))
        })
        .collect();
    dirs.sort_by_key(|(mtime, _)| std::cmp::Reverse(*mtime));

    let mut seen_pkg = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (_, dir) in dirs {
        let Ok(spec) = std::fs::read_to_string(dir.join("package.json")) else {
            continue;
        };
        let Ok(spec_v) = serde_json::from_str::<serde_json::Value>(&spec) else {
            continue;
        };
        let Some(deps) = spec_v["dependencies"].as_object() else {
            continue;
        };
        let installed_at_ms = std::fs::metadata(&dir)
            .ok()
            .and_then(|m| m.created().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        let node_modules = dir.join("node_modules");
        for pkg in deps.keys() {
            // Same package already claimed by the npm global: the cache
            // entry is another identity of the same install, not
            // collected (exact package-name equality, scoped names
            // compared whole; npx-only packages unaffected)
            if global_packages.contains(pkg.as_str()) {
                continue;
            }
            if !seen_pkg.insert(pkg.clone()) {
                continue;
            }
            // Scoped packages span two directories:
            // node_modules/@scope/pkg
            let pkg_dir = if let Some(rest) = pkg.strip_prefix('@') {
                rest.split_once('/').map_or_else(
                    || node_modules.join(pkg),
                    |(scope, name)| node_modules.join(scope).join(name),
                )
            } else {
                node_modules.join(pkg)
            };
            npx_collect_package(
                pkg,
                &pkg_dir,
                &node_modules.join(".bin"),
                installed_at_ms,
                &mut out,
            );
        }
    }
    out
}

/// A single package in the npx cache → RawTool (the primary command is
/// the bin named like the package; the rest go to bins)
fn npx_collect_package(
    pkg: &str,
    pkg_dir: &Path,
    bin_dir: &Path,
    installed_at_ms: Option<u64>,
    out: &mut Vec<RawTool>,
) {
    let Ok(json) = std::fs::read_to_string(pkg_dir.join("package.json")) else {
        return;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
        return;
    };
    let (Some(name), Some(version)) = (
        v["name"].as_str().map(str::to_string),
        v["version"].as_str().map(str::to_string),
    ) else {
        return;
    };
    let base = pkg.rsplit('/').next().unwrap_or(pkg).to_string();
    let mut bins: Vec<String> = Vec::new();
    match &v["bin"] {
        serde_json::Value::String(_) => bins.push(base.clone()),
        serde_json::Value::Object(map) => {
            bins.extend(map.keys().cloned());
        }
        _ => {}
    }
    if bins.is_empty() {
        bins.push(base.clone());
    }
    bins.sort();
    let primary = bins
        .iter()
        .find(|b| **b == base)
        .cloned()
        .unwrap_or_else(|| bins.remove(0));
    let path = {
        let shim = bin_dir.join(&primary);
        if shim.exists() {
            shim.to_string_lossy().to_string()
        } else {
            pkg_dir.to_string_lossy().to_string()
        }
    };
    let others: Vec<String> = bins.into_iter().filter(|b| *b != primary).collect();
    out.push(RawTool {
        name: primary,
        path,
        source: CliSource::Npx,
        package: Some(name),
        bins: if others.is_empty() {
            None
        } else {
            Some(others)
        },
        version: Some(version),
        installed_at_ms,
        attribution: None,
        repository: None,
        install_cmd: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
    });
}

fn classify_dir(dir: &str, npm_bin_dir: Option<&Path>, cargo_bin: &Path, home: &str) -> CliSource {
    if Some(Path::new(dir)) == npm_bin_dir {
        return CliSource::Npm;
    }
    if Path::new(dir) == cargo_bin {
        return CliSource::Cargo;
    }
    if dir == format!("{home}/go/bin") {
        return CliSource::Go;
    }
    // Note: `~/.local/bin` deliberately does **not** map to Pipx — it's
    // a public catch-all (Go installs, manual downloads, and pipx
    // installs all land there); pipx identity comes from the symlink
    // target (the pipx_venv_dir branch in discover), and what that
    // can't identify falls to Standalone. `/usr/local/bin` likewise
    // doesn't map to Homebrew — true brew entries are Cellar symlinks
    // (already captured by the earlier link resolution), and what
    // remains is precisely curl-installed standalone tools.
    // npm global bin path signatures (the fallback when `npm root -g`
    // fails)
    if dir.contains("/.nvm/versions/node/") || dir.contains("/lib/node_modules/.bin/") {
        return CliSource::Npm;
    }
    if dir.contains("/Cellar/")
        || dir.starts_with("/opt/homebrew/")
        || dir.starts_with("/usr/local/Cellar")
    {
        return CliSource::Homebrew;
    }
    CliSource::Standalone
}

/// npm global root: `npm root -g` (the one subprocess). Failure → None
/// (the npm bin directory's manifest filtering falls back to admitting
/// everything).
async fn npm_global_root(shell_path: &str) -> Option<PathBuf> {
    run_capture("npm", &["root", "-g"], shell_path, 8)
        .await
        .map(|root| PathBuf::from(root.trim()))
}

/// npm global bin directory (root stripped two levels:
/// `<prefix>/lib/node_modules` → `<prefix>/bin`)
fn npm_bin_dir_of(root: &Path) -> Option<PathBuf> {
    root.ancestors().nth(2).map(|prefix| prefix.join("bin"))
}

/// npm global manifest entry (the value of `read_npm_global_map`;
/// bin name → package identity)
#[derive(Debug, Clone)]
pub(crate) struct NpmGlobalEntry {
    pub package: String,
    pub version: String,
}

/// npm global manifest (pure fs reads of package.json under
/// `npm root -g`, steadier than parsing `npm ls` output, and it yields
/// the bin name ↔ package name mapping). Returns bin name → package
/// entry.
fn read_npm_global_map(root: &Path) -> HashMap<String, NpmGlobalEntry> {
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return map;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.starts_with('.') {
            continue;
        }
        if file_name.starts_with('@') {
            // scoped packages: @scope/pkg spans two directory levels
            if let Ok(scoped) = std::fs::read_dir(&dir) {
                for sub in scoped.flatten() {
                    collect_npm_package(&sub.path(), &mut map);
                }
            }
        } else {
            collect_npm_package(&dir, &mut map);
        }
    }
    map
}

fn collect_npm_package(dir: &Path, map: &mut HashMap<String, NpmGlobalEntry>) {
    let Ok(json) = std::fs::read_to_string(dir.join("package.json")) else {
        return;
    };
    let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&json) else {
        return;
    };
    let name = pkg["name"].as_str().map(str::to_string);
    let version = pkg["version"].as_str().map(str::to_string);
    let (Some(name), Some(version)) = (name, version) else {
        return;
    };
    // Node distributions bundle npm/corepack (corepack even provides
    // yarn/pnpm shims under borrowed names): environment components,
    // not user installs, kept out of the manifest. A user's `npm i -g
    // yarn` has name "yarn" and is unaffected.
    if name == "npm" || name == "corepack" {
        return;
    }
    let mut push_bin = |bin: &str| {
        let bin = bin.trim();
        if !bin.is_empty() {
            map.insert(
                bin.to_string(),
                NpmGlobalEntry {
                    package: name.clone(),
                    version: version.clone(),
                },
            );
        }
    };
    match &pkg["bin"] {
        serde_json::Value::String(_bin) => {
            // When bin is a path string, the bin name is the package
            // name without its scope
            let plain = name.rsplit('/').next().unwrap_or(&name).to_string();
            push_bin(&plain);
        }
        serde_json::Value::Object(bins) => {
            for bin in bins.keys() {
                push_bin(bin);
            }
        }
        _ => {}
    }
}

/// `cargo install --list`: `tauri-cli v2.11.0:` plus indented lines
/// are bin names. Returns bin name → (crate name, version).
async fn cargo_installed_map(shell_path: &str) -> HashMap<String, (String, String)> {
    let Some(output) = run_capture("cargo", &["install", "--list"], shell_path, 10).await else {
        return HashMap::new();
    };
    parse_cargo_install(&output)
}

fn parse_cargo_install(text: &str) -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    let mut current: Option<(String, String)> = None;
    for line in text.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            let bin = line.trim();
            if let Some((name, version)) = &current
                && !bin.is_empty()
            {
                map.insert(bin.to_string(), (name.clone(), version.clone()));
            }
        } else {
            current = None;
            // "tauri-cli v2.11.0:"
            let Some(rest) = line.trim().strip_suffix(':') else {
                continue;
            };
            if let Some((name, ver)) = rest.split_once(" v") {
                current = Some((name.to_string(), ver.to_string()));
            }
        }
    }
    map
}

/// Install commands from interactive history (zsh first, bash
/// fallback; purely local parsing). Large histories (tens of MB) lend
/// the lossy Cow straight to the parser without a to_string copy —
/// parsing yields only install hits, the raw text never stays
/// resident.
fn history_hits(home: &str) -> Vec<HistoryHit> {
    for candidate in [".zsh_history", ".bash_history"] {
        let path = format!("{home}/{candidate}");
        if let Ok(bytes) = std::fs::read(&path) {
            return attribution::parse_history(&String::from_utf8_lossy(&bytes));
        }
    }
    Vec::new()
}

/// npm debug-log forensics: find global-install argv in the last 90
/// days of `~/.npm/_logs/`
fn npm_log_hits(home: &str) -> Vec<NpmLogHit> {
    let dir = format!("{home}/.npm/_logs");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() - 90 * 24 * 3600)
        .unwrap_or(0);
    let mut hits = Vec::new();
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .collect();
    files.sort_by_key(|e| {
        std::cmp::Reverse(e.metadata().map(|m| m.modified().ok()).unwrap_or(None))
    });
    for entry in files.into_iter().take(200) {
        let filename = entry.file_name().to_string_lossy().to_string();
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(age) = modified.duration_since(std::time::UNIX_EPOCH) else {
            continue;
        };
        if age.as_secs() < cutoff {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            for mut hit in attribution::parse_npm_log(&text) {
                hit.at_ms = attribution::npm_log_filename_ms(&filename);
                hits.push(hit);
            }
        }
    }
    hits
}

/// Per-tool forensics: history hits first; npm logs testify only when
/// history is absent
fn forensics(
    tool: &RawTool,
    history: &[HistoryHit],
    npm_logs: &[NpmLogHit],
) -> Option<Attribution> {
    let matches_target = |target: &str| {
        tool.package.as_deref() == Some(target)
            || tool.name == target
            || tool
                .package
                .as_deref()
                .is_some_and(|p| p.rsplit('/').next() == Some(target))
    };
    for hit in history {
        if matches_target(&hit.target)
            && attribution::history_matches_birthtime(hit.at_ms, tool.installed_at_ms)
        {
            return Some(attribution::merge(
                Attribution::unknown(),
                Evidence::History {
                    command: hit.command.clone(),
                    at_ms: hit.at_ms,
                },
            ));
        }
    }
    for hit in npm_logs {
        if matches_target(&hit.target) {
            return Some(attribution::merge(
                Attribution::unknown(),
                Evidence::NpmLog { at_ms: hit.at_ms },
            ));
        }
    }
    None
}

/// Aggregate per package: multiple bins of the same (source, package)
/// merge into one entry (ffmpeg/ffprobe/… → one card). Primary-command
/// choice: the bin named like the package wins (ffmpeg package →
/// ffmpeg), otherwise the first in PATH order (ripgrep package → rg);
/// the identity key is based on the primary command, identical to that
/// bin's own key before aggregation, so existing manual annotations
/// stay attached. Fact merging: install time takes the earliest (first
/// written to disk), last-used the latest (any command of the package
/// being used counts as in use), attribution the first with evidence.
/// Single bins and package-less entries (standalone binaries) pass
/// through unchanged.
fn aggregate_packages(raw: Vec<RawTool>) -> Vec<RawTool> {
    use std::collections::{HashMap, HashSet};

    let mut groups: HashMap<(CliSource, String), Vec<usize>> = HashMap::new();
    for (i, t) in raw.iter().enumerate() {
        if let Some(pkg) = &t.package {
            groups.entry((t.source, pkg.clone())).or_default().push(i);
        }
    }

    struct Merge {
        bins: Vec<String>,
        installed_at_ms: Option<u64>,
        attribution: Option<Attribution>,
    }
    let mut merges: HashMap<usize, Merge> = HashMap::new();
    let mut absorbed: HashSet<usize> = HashSet::new();
    for members in groups.values() {
        if members.len() < 2 {
            continue;
        }
        let pkg = raw[members[0]].package.clone().unwrap_or_default();
        let base = pkg.rsplit('/').next().unwrap_or(&pkg);
        let lead = *members
            .iter()
            .find(|&&j| raw[j].name == base)
            .unwrap_or(&members[0]);
        let mut m = Merge {
            bins: Vec::new(),
            installed_at_ms: None,
            attribution: None,
        };
        for &j in members {
            if j == lead {
                continue;
            }
            absorbed.insert(j);
            m.bins.push(raw[j].name.clone());
            m.installed_at_ms = min_opt(m.installed_at_ms, raw[j].installed_at_ms);
            if m.attribution.is_none() {
                m.attribution = raw[j].attribution.clone();
            }
        }
        merges.insert(lead, m);
    }

    let mut out = Vec::with_capacity(raw.len() - absorbed.len());
    for (i, mut t) in raw.into_iter().enumerate() {
        if absorbed.contains(&i) {
            continue;
        }
        if let Some(mut m) = merges.remove(&i) {
            m.bins.sort();
            t.installed_at_ms = min_opt(t.installed_at_ms, m.installed_at_ms);
            if t.attribution.is_none() {
                t.attribution = m.attribution;
            }
            t.bins = Some(m.bins);
        }
        out.push(t);
    }
    out
}

fn min_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, b) => b,
    }
}

/// Version probing: --version output parsing (dotted numbers first; a
/// dotless token is never guessed at)
#[test]
fn parse_version_line_prefers_dotted_token() {
    assert_eq!(
        parse_version_line("dsh version 1.2.3 (build 88)\n").as_deref(),
        Some("1.2.3")
    );
    assert_eq!(
        parse_version_line("tapd-cli v2.0.1\n").as_deref(),
        Some("2.0.1")
    );
    assert_eq!(
        parse_version_line("Homebrew 4.5.6\n").as_deref(),
        Some("4.5.6")
    );
    assert_eq!(parse_version_line("level 2\n"), None);
    assert_eq!(parse_version_line(""), None);
}

/// Latest-version extraction from self-check command output: the
/// multi-line tapd-cli real shape (first line is Current) must take the
/// Latest line, not treat the current version as the latest (hit on a
/// real machine)
#[test]
fn parse_latest_version_prefers_keyword_then_max() {
    let tapd =
        "Current: 1.9.6\nLatest : 1.14.0\n\n⚠️  有新版本可用，运行 `tapd-cli self update` 升级\n";
    assert_eq!(parse_latest_version(tapd).as_deref(), Some("1.14.0"));
    // Keyword lines (English, case-insensitive)
    assert_eq!(
        parse_latest_version("tool 1.0.0\nLATEST: 3.2.1\n").as_deref(),
        Some("3.2.1")
    );
    // No keyword: the maximum over the whole output is the latest
    assert_eq!(
        parse_latest_version("Current: 1.9.6\nNew: 1.14.0\n").as_deref(),
        Some("1.14.0")
    );
    // Arrow upgrade line (a distilled real dws upgrade --check shape):
    // the version after the arrow is the answer, even if the release
    // notes mention a higher beta number (the arrow signal outranks
    // taking the max)
    let dws = "  检查更新...\n\n  新版本可用:  v1.0.60 → v1.0.62\n  发布日期:    2026-09-16\n  更新内容:\n    • This stable release promotes the sealed v1.0.62-beta.8 baseline.\n\n  运行 dws upgrade 进行升级\n";
    assert_eq!(parse_latest_version(dws).as_deref(), Some("1.0.62"));
    // Output when already up to date: the keyword line gives
    // latest==current (status judged "up to date")
    assert_eq!(
        parse_latest_version("已是最新版本 v1.0.62\n").as_deref(),
        Some("1.0.62")
    );
    // Single-line output works as usual
    assert_eq!(parse_latest_version("2.5.0\n").as_deref(), Some("2.5.0"));
    // Unparseable → None
    assert_eq!(parse_latest_version("all good\n"), None);
}

/// codesign output parsing (real shapes from fixtures)
#[test]
fn parse_codesign_output_matrix() {
    // System signature (certificate chain): Authority= lines present →
    // true
    let signed = "Executable=/bin/ls\nIdentifier=com.apple.ls\nFormat=Mach-O thin (arm64)\n\
                  CodeDirectory v=20400 size=582 flags=0x0(none)\n\
                  Authority=Software Signing\n\
                  Authority=Apple Code Signing Certification Authority\n\
                  Authority=Apple Root CA\n";
    assert_eq!(parse_codesign_output(signed), Some(true));
    // Developer ID signature (the norm for third-party tools)
    let dev_id = "Executable=/usr/local/bin/tool\nIdentifier=dev.tool\n\
                  Authority=Developer ID Application: Acme Inc. (ABCD1234)\n\
                  Authority=Developer ID Certification Authority\n";
    assert_eq!(parse_codesign_output(dev_id), Some(true));
    // Unsigned (Mach-O): a definitive negative → false
    assert_eq!(
        parse_codesign_output("tool: code object is not signed at all\n"),
        Some(false)
    );
    // ad-hoc signature (common for curl|sh-installed tools): no
    // verifiable identity → false
    assert_eq!(
        parse_codesign_output("Executable=/x/dws\nIdentifier=dws\nSignature=adhoc\n"),
        Some(false)
    );
    // Other abnormal shapes → None (undeterminable, unrendered)
    assert_eq!(
        parse_codesign_output("codesign: some unexpected error\n"),
        None
    );
    assert_eq!(parse_codesign_output(""), None);
}

/// Real-machine behavior of signature probing (on macOS /bin/ls is
/// always system-signed; scripts aren't Mach-O)
#[tokio::test]
async fn probe_code_signature_on_real_files() {
    // System binary: carries a certificate chain → Some(true)
    assert_eq!(
        probe_code_signature("/bin/ls", PROBE_TIMEOUT).await,
        Some(true)
    );
    // Non-Mach-O (script) → None (undeterminable)
    let dir = std::env::temp_dir().join(format!("nt-cli-sign-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("tool.sh");
    std::fs::write(&script, "#!/bin/sh\necho hi\n").unwrap();
    assert_eq!(
        probe_code_signature(script.to_string_lossy().as_ref(), PROBE_TIMEOUT).await,
        None,
        "a script is not Mach-O; the signature is undeterminable"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Mach-O magic detection: 64-bit/32-bit/fat, both endiannesses;
/// non-binaries rejected
#[test]
fn macho_magic_detection() {
    let dir = std::env::temp_dir().join(format!("nt-cli-macho-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mk = |name: &str, bytes: &[u8]| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().to_string()
    };
    // 0xFEEDFACF / 0xFEEDFACE (be), 0xCFFAEDFE (le 64-bit), fat (CAFE
    // BABE)
    assert!(is_macho_file(&mk(
        "m64",
        &[0xCF, 0xFA, 0xED, 0xFE, 0, 0, 0, 1]
    )));
    assert!(is_macho_file(&mk(
        "m64be",
        &[0xFE, 0xED, 0xFA, 0xCF, 0, 0, 0, 1]
    )));
    assert!(is_macho_file(&mk(
        "m32",
        &[0xCE, 0xFA, 0xED, 0xFE, 0, 0, 0, 1]
    )));
    assert!(is_macho_file(&mk(
        "fat",
        &[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 2]
    )));
    assert!(!is_macho_file(&mk("script", b"#!/bin/sh\n")));
    assert!(!is_macho_file(&mk("empty", b"")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn probe_version_falls_back_times_out_and_guards_headless() {
    let dir = std::env::temp_dir().join(format!("nt-cli-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mk = |name: &str, body: &str| {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p.to_string_lossy().to_string()
    };
    // The normal --version path
    let ok = mk(
        "ok-tool",
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"dsh version 1.2.3\"; exit 0; fi\nexit 1\n",
    );
    assert_eq!(
        probe_version(&ok, "/usr/bin:/bin", PROBE_TIMEOUT)
            .await
            .as_deref(),
        Some("1.2.3")
    );
    // --version fails, falls back to -V
    let dash_v = mk(
        "v-tool",
        "#!/bin/sh\nif [ \"$1\" = \"-V\" ]; then echo \"tool v2.0.1\"; exit 0; fi\nexit 1\n",
    );
    assert_eq!(
        probe_version(&dash_v, "/usr/bin:/bin", PROBE_TIMEOUT)
            .await
            .as_deref(),
        Some("2.0.1")
    );
    // Both flags fail → None (no guessing)
    let silent = mk("silent-tool", "#!/bin/sh\nexit 0\n");
    assert_eq!(
        probe_version(&silent, "/usr/bin:/bin", PROBE_TIMEOUT).await,
        None
    );
    // A hanging script → killed by the short timeout, returns None
    let hangs = mk("hang-tool", "#!/bin/sh\nsleep 30\n");
    assert_eq!(probe_version(&hangs, "/usr/bin:/bin", 1).await, None);
    // headless-guard injection (the targeted insurance against
    // Java-family GUI launchers), verified via the side-effect file
    let envlog = dir.join("envlog.txt");
    let envp = mk(
        "env-tool",
        &format!(
            "#!/bin/sh\nprintf \"%s\" \"$JAVA_TOOL_OPTIONS\" > {}\necho \"1.0.0\"\n",
            envlog.display()
        ),
    );
    assert_eq!(
        probe_version(&envp, "/usr/bin:/bin", PROBE_TIMEOUT)
            .await
            .as_deref(),
        Some("1.0.0")
    );
    let injected = std::fs::read_to_string(&envlog).unwrap_or_default();
    assert!(
        injected.contains("headless"),
        "JAVA_TOOL_OPTIONS not injected: {injected:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Aggregate per package: multi-bin merges into one entry, the primary
/// command is the package-named one, facts merge by earliest/latest
#[test]
fn aggregate_packages_merges_multibin() {
    let bin = |name: &str, installed: Option<u64>| RawTool {
        name: name.into(),
        path: format!("/opt/homebrew/bin/{name}"),
        source: CliSource::Homebrew,
        package: Some("ffmpeg".into()),
        bins: None,
        version: Some("8.1.1".into()),
        installed_at_ms: installed,
        attribution: None,
        repository: None,
        install_cmd: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
    };
    // PATH order: ffprobe appears first, but the primary command should
    // be ffmpeg, named like the package
    let raw = vec![
        bin("ffprobe", Some(5_000)),
        bin("ffmpeg", Some(9_000)),
        bin("ffplay", Some(5_000)),
    ];
    let mut out = aggregate_packages(raw);
    assert_eq!(out.len(), 1, "three bins aggregate into one entry");
    let t = out.first_mut().unwrap();
    assert_eq!(
        t.name, "ffmpeg",
        "the bin named like the package becomes the primary"
    );
    assert_eq!(
        t.bins.as_deref(),
        Some(&["ffplay".to_string(), "ffprobe".to_string()][..]),
        "the other commands go to bins (alphabetical), excluding the primary"
    );
    assert_eq!(
        t.installed_at_ms,
        Some(5_000),
        "install time takes the earliest"
    );
}

#[test]
fn aggregate_packages_keeps_single_and_unpackaged() {
    let mk = |name: &str, pkg: Option<&str>| RawTool {
        name: name.into(),
        path: format!("/bin/{name}"),
        source: CliSource::Standalone,
        package: pkg.map(str::to_string),
        bins: None,
        version: None,
        installed_at_ms: None,
        attribution: None,
        repository: None,
        install_cmd: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
    };
    // Package name differs from the bin name (ripgrep→rg): no
    // same-named bin, the first in PATH order becomes the primary
    let rg = mk("rg", Some("ripgrep"));
    let raw = vec![rg, mk("ripgrep-all", Some("ripgrep")), mk("dws", None)];
    let out = aggregate_packages(raw);
    assert_eq!(out.len(), 2);
    let pkg = out
        .iter()
        .find(|t| t.package.as_deref() == Some("ripgrep"))
        .unwrap();
    assert_eq!(
        pkg.name, "rg",
        "without a same-named bin, the PATH-first entry becomes the primary"
    );
    assert_eq!(pkg.bins.as_deref(), Some(&["ripgrep-all".to_string()][..]));
    let dws = out.iter().find(|t| t.package.is_none()).unwrap();
    assert_eq!(dws.name, "dws");
    assert_eq!(dws.bins, None, "standalone binaries don't aggregate");
}

/// Batch-probe `--version` for tools without version metadata (bounded
/// concurrency; 2s timeout each)
async fn probe_missing_versions(raw: &mut [RawTool], shell_path: &str) {
    let targets: Vec<(usize, String)> = raw
        .iter()
        .enumerate()
        .filter(|(_, t)| t.version.is_none() && !t.path.is_empty())
        .map(|(i, t)| (i, t.path.clone()))
        .collect();
    if targets.is_empty() {
        return;
    }
    let mut set = tokio::task::JoinSet::new();
    for (i, path) in targets {
        let sp = shell_path.to_string();
        set.spawn(async move { (i, probe_version(&path, &sp, PROBE_TIMEOUT).await) });
        // Bounded concurrency: arbitrary binaries are being probed;
        // they can't all start at once
        while set.len() >= PROBE_CONCURRENCY {
            if let Some(Ok((i, v))) = set.join_next().await
                && let Some(v) = v
            {
                raw[i].version = Some(v);
            }
        }
    }
    while let Some(Ok((i, v))) = set.join_next().await
        && let Some(v) = v
    {
        raw[i].version = Some(v);
    }
}

/// Per-probe timeout; tests use a shorter value. Also reused by the
/// engine's immediate backfill after upgrades
pub(crate) const PROBE_TIMEOUT: u64 = 2;
const PROBE_CONCURRENCY: usize = 8;

/// Code-signature enrichment for standalone-installed tools (no
/// package-manager metadata): only Standalone/Unknown entries without a
/// package name are probed; entries whose size **matches** in
/// `signed_known` (identity key → byte size) skip re-probing — codesign
/// is a subprocess not worth rerunning in full every round; but once a
/// standalone tool self-upgrades and swaps the binary, the size changes
/// and the old signature verdict no longer matches the new binary, so
/// it must be re-probed (the size comes free from the same round's
/// discover fs metadata, zero extra cost). Old entries without a size
/// (pre-upgrade cache) can't prove immutability; one re-probe puts the
/// size into the snapshot, and later rounds restore the fast path.
/// Bounded concurrency as in [`probe_missing_versions`].
async fn probe_standalone_signatures(
    raw: &mut [RawTool],
    signed_known: &std::collections::HashMap<String, u64>,
) {
    let targets: Vec<(usize, String)> = raw
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            matches!(t.source, CliSource::Standalone | CliSource::Unknown)
                && t.package.is_none()
                && !t.path.is_empty()
                && t.code_signed.is_none()
                && !t.file_size.is_some_and(|size| {
                    signed_known.get(&identity_key(t.source, None, &t.name, &t.path)) == Some(&size)
                })
        })
        .map(|(i, t)| (i, t.path.clone()))
        .collect();
    if targets.is_empty() {
        return;
    }
    let mut set = tokio::task::JoinSet::new();
    for (i, path) in targets {
        set.spawn(async move { (i, probe_code_signature(&path, PROBE_TIMEOUT).await) });
        while set.len() >= PROBE_CONCURRENCY {
            if let Some(Ok((i, v))) = set.join_next().await
                && let Some(v) = v
            {
                raw[i].code_signed = Some(v);
            }
        }
    }
    while let Some(Ok((i, v))) = set.join_next().await
        && let Some(v) = v
    {
        raw[i].code_signed = Some(v);
    }
}

/// Query an executable's code signature: `codesign -dv --verbose=2`
/// (a read-only query — a different class from `--version` probing,
/// with no GUI side effects; the guard pattern still applies —
/// run_child's 2s timeout + kill_on_drop + process-group kill + null
/// stdin).
/// Non-Mach-O (scripts etc.)/command absent/timeout → None
/// (undeterminable, not rendered by the UI); output containing
/// `Authority=` → Some(true) (signed with a certificate chain);
/// unsigned/ad-hoc → Some(false) — ad-hoc has no verifiable identity
/// and is presented as unsigned.
pub(crate) async fn probe_code_signature(path: &str, timeout_secs: u64) -> Option<bool> {
    if !is_macho_file(path) {
        return None;
    }
    let mut cmd = tokio::process::Command::new("codesign");
    cmd.args(["-dv", "--verbose=2", path]);
    match run_child(cmd, timeout_secs).await {
        ChildRun::Done(out) => {
            // codesign's -dv info goes to stderr; both streams are
            // merged for parsing
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            parse_codesign_output(&text)
        }
        // Timeout/spawn failure (systems without codesign):
        // undeterminable
        ChildRun::Timeout | ChildRun::SpawnFailed(_) => None,
    }
}

/// Parsing `codesign -dv --verbose=2` output (fixture unit tests
/// below):
/// - contains `Authority=` → Some(true);
/// - "code object is not signed at all" / `Signature=adhoc` →
///   Some(false);
/// - other abnormal shapes → None (undeterminable).
pub(crate) fn parse_codesign_output(text: &str) -> Option<bool> {
    if text.contains("Authority=") {
        return Some(true);
    }
    if text.contains("code object is not signed at all") || text.contains("Signature=adhoc") {
        return Some(false);
    }
    None
}

/// Mach-O magic detection (including fat/universal binaries; both
/// endiannesses). Signature queries only make sense for real Mach-O
/// files; scripts/data files are directly undeterminable.
fn is_macho_file(path: &str) -> bool {
    use std::io::Read as _;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return false;
    }
    matches!(
        u32::from_be_bytes(magic),
        0xFEED_FACE | 0xFEED_FACF | 0xCAFE_BABE | 0xCEFA_EDFE | 0xCFFA_EDFE | 0xBEBA_FECA
    )
}

/// A finished subprocess's output (raw stdout/stderr bytes + exit
/// status)
pub(crate) struct ChildOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub success: bool,
    pub code: Option<i32>,
}

/// The three outcomes of [`run_child`]: finished normally / timed out
/// (whole group already killed) / failed to start
pub(crate) enum ChildRun {
    Done(ChildOutput),
    Timeout,
    /// Spawn or reap failure, carrying a human-readable reason
    SpawnFailed(String),
}

/// Run one subprocess to completion and capture its output (the unified
/// choke point for CLI-domain subprocesses). The full lesson of the
/// jconsole incident: `kill_on_drop` sends SIGKILL only to the
/// **direct child**; wrapper scripts (`#!/bin/sh` shims) and
/// grandchildren spawned by package managers need the process-group
/// kill as backup — everything here gets `process_group(0)` into its
/// own group (same construction as the service domain's launch), and
/// on timeout `killpg(SIGKILL)` clears the whole group, leaving no
/// orphans.
pub(crate) async fn run_child(mut cmd: tokio::process::Command, timeout_secs: u64) -> ChildRun {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        // Own process group (pgid == child pid): only then can one
        // killpg clear the whole group on timeout, without hitting the
        // engine's own group by mistake
        .process_group(0);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ChildRun::SpawnFailed(format!("{e}")),
    };
    let pgid = child.id().unwrap_or_default();
    match tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(out)) => ChildRun::Done(ChildOutput {
            success: out.status.success(),
            code: out.status.code(),
            stdout: out.stdout,
            stderr: out.stderr,
        }),
        Ok(Err(e)) => ChildRun::SpawnFailed(format!("{e}")),
        Err(_) => {
            // Timeout: the wait_with_output future has been dropped
            // (kill_on_drop only reaches the direct child);
            // grandchildren need killpg to clear the field
            // SAFETY: only calls libc killpg with a valid pid from spawn
            let _ = unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
            ChildRun::Timeout
        }
    }
}

/// Same process-group discipline as [`run_child`], but stdout/stderr
/// are forwarded chunk by chunk to `on_chunk` (the live tail of action
/// output; both streams merged, inter-chunk order not guaranteed to
/// match the terminal byte for byte — good enough for a tail view),
/// while the full split outputs are still returned at the end (error
/// tail lines/version parsing want exact text).
/// Action paths only (update/uninstall/custom commands); probe and
/// other high-frequency paths keep using [`run_child`] and don't pay
/// for the read pipeline's complexity.
/// Same process-group discipline as [`run_child`], but stdout/stderr
/// are forwarded chunk by chunk to `on_chunk` (the live tail of action
/// output; both streams fed merged, inter-chunk order not guaranteed to
/// match the terminal byte for byte — good enough for a tail view),
/// while the full **split** outputs are still returned at the end
/// (error tail lines/version parsing want exact text — stderr must not
/// be folded into stdout: spawn_cli_action's error path reads stderr).
/// Action paths only (update/uninstall/custom commands); probe and
/// other high-frequency paths keep using [`run_child`] and don't pay
/// for the read pipeline's complexity.
pub(crate) async fn run_child_streaming(
    mut cmd: tokio::process::Command,
    timeout_secs: u64,
    mut on_chunk: impl FnMut(Vec<u8>) + Send,
) -> ChildRun {
    use tokio::io::AsyncReadExt;
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ChildRun::SpawnFailed(format!("{e}")),
    };
    let pgid = child.id().unwrap_or_default();
    // Each read end forwards into the channel; (is_stderr, bytes)
    // preserves the split, the feed is the merged view. Once both
    // reader tasks exit (pipe EOF) the channel closes and rx knows it's
    // drained
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(bool, Vec<u8>)>();
    // stdout/stderr have different types (ChildStdout/ChildStderr); one
    // reader task each
    let readers = [
        child.stdout.take().map(|mut pipe| {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match pipe.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send((false, buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
        }),
        child.stderr.take().map(|mut pipe| {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match pipe.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send((true, buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
        }),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    drop(tx); // the local sender retires so rx can sense closure once both readers end

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    fn absorb(tag: bool, bytes: &[u8], out: &mut Vec<u8>, err: &mut Vec<u8>) {
        if tag {
            err.extend_from_slice(bytes);
        } else {
            out.extend_from_slice(bytes);
        }
    }
    let run = async {
        // The loop-break value directly yields the exit state: both
        // exits (pipes drained → await exit / child exits first) assign
        // exactly once, no dead intermediate Option
        let mut wait = std::pin::pin!(child.wait());
        let status = loop {
            tokio::select! {
                chunk = rx.recv() => match chunk {
                    Some((tag, bytes)) => {
                        on_chunk(bytes.clone());
                        absorb(tag, &bytes, &mut stdout, &mut stderr);
                    }
                    None => break wait.as_mut().await,
                },
                st = &mut wait => break st,
            }
        };
        // When the child exits first, the pipes may still hold
        // uncollected chunks — drain until the channel closes (both
        // readers exit on EOF + tx dropped → recv returns None,
        // naturally drained, no try_recv scan-empty race that could
        // drop chunks). on_chunk keeps feeding as usual: the run future
        // hasn't completed and the caller is still awaiting — there is
        // no "already wrapping up"; the archive and the return value
        // share the same completeness (CI failure on record: a
        // fast-exiting command with small output had whole chunks go to
        // the drain; the try_recv version neither fed the archive nor
        // reliably filled the return value)
        while let Some((tag, bytes)) = rx.recv().await {
            on_chunk(bytes.clone());
            absorb(tag, &bytes, &mut stdout, &mut stderr);
        }
        match status {
            Ok(st) => Some((st.success(), st.code())),
            Err(_) => None,
        }
    };

    match tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), run).await {
        Ok(Some((success, code))) => {
            for r in readers {
                let _ = r.await;
            }
            ChildRun::Done(ChildOutput {
                success,
                code,
                stdout,
                stderr,
            })
        }
        Ok(None) => ChildRun::SpawnFailed("failed to wait for child process exit".into()),
        Err(_) => {
            // Timeout: killpg clears the whole group; the reader tasks
            // wrap up on pipe EOF (an extra abort as backup)
            // SAFETY: only calls libc killpg with a valid pid from spawn
            let _ = unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
            for r in readers {
                r.abort();
            }
            ChildRun::Timeout
        }
    }
}

/// Probe a single binary's version: `--version` first, then `-V` on
/// failure (the clap convention). Triple protection: headless
/// injection (GUI launchers throw instead of opening a window),
/// timeout + process-group kill ([`run_child`], no orphans), closed
/// stdin.
pub(crate) async fn probe_version(
    path: &str,
    shell_path: &str,
    timeout_secs: u64,
) -> Option<String> {
    for flag in ["--version", "-V"] {
        let mut cmd = tokio::process::Command::new(path);
        cmd.arg(flag)
            .env("PATH", shell_path)
            // jconsole guard: Java-family GUI launchers throw and exit
            // under headless instead of opening a window
            .env("JAVA_TOOL_OPTIONS", "-Djava.awt.headless=true");
        match run_child(cmd, timeout_secs).await {
            ChildRun::Done(out) if out.success => {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(v) = parse_version_line(&text) {
                    return Some(v);
                }
            }
            // Timeout/spawn failure: give up immediately (the timed-out
            // process group is already killed; retrying with the other
            // flag is pointless)
            ChildRun::Timeout | ChildRun::SpawnFailed(_) => return None,
            ChildRun::Done(_) => {}
        }
    }
    None
}

/// Capture a single binary's full help text (verbatim for the manual
/// panel, not parsed, not cached): the three channels `--help` → `-h`
/// → `help`, stdout+stderr merged (GNU tools often print help to
/// stderr), no exit-code gate (git-style -h exits 129 yet the output
/// is valid). Guards as in probe_version ([`run_child`]:
/// process-group kill against orphans); the timeout is relaxed to 3s
/// (help generation is occasionally slower than version printing).
/// Called on demand by the detail page's "subcommands" card, never in
/// the scan.
pub(crate) async fn capture_help(
    path: &str,
    shell_path: &str,
    timeout_secs: u64,
) -> Option<String> {
    // The third channel, the `help` subcommand: quite a few tools only
    // recognize it (old-style/homegrown CLIs don't parse flags)
    for flag in ["--help", "-h", "help"] {
        let mut cmd = tokio::process::Command::new(path);
        cmd.arg(flag)
            .env("PATH", shell_path)
            .env("JAVA_TOOL_OPTIONS", "-Djava.awt.headless=true");
        let ChildRun::Done(out) = run_child(cmd, timeout_secs).await else {
            // Timeout/spawn failure moves to the next flag (original
            // semantics; the timed-out process group is already killed)
            continue;
        };
        let mut text = String::from_utf8_lossy(&out.stdout).to_string();
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        if text.lines().any(|l| l.contains("  ") || l.contains(": ")) {
            return Some(text);
        }
    }
    None
}

/// All dotted version tokens in a line (`v1.0.60 → v1.0.62` →
/// ["1.0.60", "1.0.62"])
fn version_tokens(line: &str) -> Vec<String> {
    line.split_whitespace()
        .filter_map(|tok| {
            let t = tok.trim_start_matches('v');
            (t.split('.').count() > 1
                && t.chars().next().is_some_and(|c| c.is_ascii_digit())
                && t.len() <= 24)
                .then(|| t.to_string())
        })
        .collect()
}

/// Take the latest version number from **self-check command** output.
/// Such output is often multi-line with the current version first
/// (tapd-cli: `Current: 1.9.6` / `Latest : 1.14.0`) — looking only at
/// the first line mistakes the current version for the latest (hit on
/// a real machine). Three-layer strategy:
/// 1. Lines containing the latest/最新 keyword win (that line's dotted
///    version is the answer);
/// 2. **Arrow upgrade lines** (`新版本可用: v1.0.60 → v1.0.62`, real dws
///    shape) — the version after the arrow is the answer (take the
///    line's last version token; when the keyword strategy can't
///    override it, it outranks taking the max: release-note bodies may
///    mention higher beta numbers);
/// 3. None of the above → take the **maximum** of all dotted version
///    numbers in the output. Unparseable → None (no guessing).
pub(crate) fn parse_latest_version(text: &str) -> Option<String> {
    let mut all: Vec<String> = Vec::new();
    let mut arrow: Option<String> = None;
    for line in text.lines() {
        let lower = line.to_lowercase();
        let keyword = lower.contains("latest") || line.contains("最新");
        let versions = version_tokens(line);
        if let (true, Some(first)) = (keyword, versions.first()) {
            return Some(first.clone());
        }
        if (line.contains('→') || line.contains("->")) && versions.len() >= 2 && arrow.is_none() {
            arrow = versions.last().cloned();
        }
        if let Some(v) = versions.first() {
            all.push(v.clone());
        }
    }
    arrow.or_else(|| {
        all.into_iter().reduce(|a, b| {
            if super::status::compare_version(&b, &a) == std::cmp::Ordering::Greater {
                b
            } else {
                a
            }
        })
    })
}

/// Take a version token from `--version` output: prefer the segment
/// with dotted numbers ("dsh version 1.2.3" → "1.2.3"; "tapd-cli
/// v2.0.1" → "2.0.1"); nothing found means non-version output (no
/// guessing). The server's githost adapter also uses it to extract
/// versions from git tags ("tapd-cli-v1.4.0" → "1.4.0").
pub fn parse_version_line(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    if first.is_empty() {
        return None;
    }
    for tok in first.split_whitespace() {
        let t = tok.trim_start_matches('v');
        let dotted =
            t.split('.').count() > 1 && t.chars().next().is_some_and(|c| c.is_ascii_digit());
        if dotted && t.len() <= 24 {
            return Some(t.to_string());
        }
    }
    None
}

/// Run a subprocess capturing stdout (the user's real PATH injected;
/// failure/timeout returns None — never aborts the scan with an error).
/// Process-group kill and timeout handling per [`run_child`].
async fn run_capture(
    program: &str,
    args: &[&str],
    shell_path: &str,
    timeout_secs: u64,
) -> Option<String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).env("PATH", shell_path);
    match run_child(cmd, timeout_secs).await {
        ChildRun::Done(out) if out.success => {
            Some(String::from_utf8_lossy(&out.stdout).to_string())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_exec(dir: &Path, name: &str) -> String {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
        }
        p.to_string_lossy().to_string()
    }

    #[test]
    fn discover_classifies_and_skips_system_dirs() {
        let dir = std::env::temp_dir().join(format!("nt-cli-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let brew = dir.join("brew"); // fake brew prefix (path hits Cellar via symlinks)
        let cellar = brew.join("Cellar/gh/2.97.0/bin");
        let bin = brew.join("bin");
        let cargo = dir.join("cargo-bin");
        let custom = dir.join("mybin");
        for d in [&cellar, &bin, &cargo, &custom] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Explicit install receipt: discover admits only
        // installed_on_request=true (or missing)
        std::fs::write(
            brew.join("Cellar/gh/2.97.0/INSTALL_RECEIPT.json"),
            r#"{"installed_on_request":true,"installed_as_dependency":false}"#,
        )
        .unwrap();
        write_exec(&cellar, "gh");
        #[cfg(unix)]
        std::os::unix::fs::symlink("../Cellar/gh/2.97.0/bin/gh", bin.join("gh")).unwrap();
        write_exec(&cargo, "cargo-tauri");
        write_exec(&custom, "mytool");

        let path_env = format!(
            "/usr/bin:{}:{}:{}",
            bin.display(),
            cargo.display(),
            custom.display()
        );
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            &cargo,
            &empty,
            "/nonexistent-home",
        );
        // /usr/bin excluded (system directory); the other three are
        // present
        assert_eq!(raw.len(), 3);
        let gh = raw.iter().find(|t| t.name == "gh").unwrap();
        assert_eq!(gh.source, CliSource::Homebrew);
        assert_eq!(gh.package.as_deref(), Some("gh"));
        assert_eq!(gh.version.as_deref(), Some("2.97.0"));
        assert!(gh.installed_at_ms.is_some(), "birthtime obtainable");
        let ct = raw.iter().find(|t| t.name == "cargo-tauri").unwrap();
        assert_eq!(ct.source, CliSource::Cargo);
        let mt = raw.iter().find(|t| t.name == "mytool").unwrap();
        assert_eq!(mt.source, CliSource::Standalone);
        assert_eq!(
            mt.version, None,
            "standalone binaries have no metadata → version unknown (no subprocess probing)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The brew dependency tree is the manifest's biggest noise source:
    /// dependency formulas (installed_on_request=false) must be
    /// filtered out; missing receipts admit conservatively
    #[test]
    fn brew_dependency_formulae_filtered() {
        let dir = std::env::temp_dir().join(format!("nt-cli-brewdep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let brew = dir.join("brew");
        let cellar = brew.join("Cellar");
        let bin = brew.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (formula, on_request) in [("gh", "true"), ("pcre2", "false")] {
            let fdir = cellar.join(formula).join("1.0.0/bin");
            std::fs::create_dir_all(&fdir).unwrap();
            std::fs::write(
                cellar.join(formula).join("1.0.0/INSTALL_RECEIPT.json"),
                format!(r#"{{"installed_on_request":{on_request}}}"#),
            )
            .unwrap();
            write_exec(&fdir, formula);
            #[cfg(unix)]
            std::os::unix::fs::symlink(
                format!("../Cellar/{formula}/1.0.0/bin/{formula}"),
                bin.join(formula),
            )
            .unwrap();
        }
        // A formula without a receipt (abnormal shape) → admitted
        // conservatively
        let legacy = cellar.join("old-tool/0.9.0/bin");
        std::fs::create_dir_all(&legacy).unwrap();
        write_exec(&legacy, "old-tool");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../Cellar/old-tool/0.9.0/bin/old-tool",
            bin.join("old-tool"),
        )
        .unwrap();

        let path_env = format!("{}", bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        let names: Vec<&str> = raw.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["gh", "old-tool"],
            "dependency formulas filtered, explicit/no-receipt ones kept"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// brew cask: Caskroom symlinks admitted wholesale (no dependency
    /// tree), carrying the cask flag, comma-repack suffixes normalized
    /// (real musescore shape)
    #[test]
    fn caskroom_links_attributed_with_cask_flag() {
        let dir = std::env::temp_dir().join(format!("nt-cli-cask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let flutter = dir.join("Caskroom/flutter/3.47.2/flutter/bin");
        let mscore = dir.join("Caskroom/musescore/4.7.2.260525085,4.7.2");
        let bin = dir.join("bin");
        for d in [&flutter, &mscore, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&flutter, "flutter");
        write_exec(&mscore, "mscore");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../Caskroom/flutter/3.47.2/flutter/bin/flutter",
            bin.join("flutter"),
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../Caskroom/musescore/4.7.2.260525085,4.7.2/mscore",
            bin.join("mscore"),
        )
        .unwrap();

        let path_env = format!("{}", bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        assert_eq!(raw.len(), 2, "casks have no dependency tree, all admitted");
        let fl = raw.iter().find(|t| t.name == "flutter").unwrap();
        assert_eq!(fl.source, CliSource::Homebrew);
        assert!(fl.cask);
        assert_eq!(fl.package.as_deref(), Some("flutter"));
        assert_eq!(fl.version.as_deref(), Some("3.47.2"));
        let ms = raw.iter().find(|t| t.name == "mscore").unwrap();
        assert!(ms.cask);
        assert_eq!(
            ms.version.as_deref(),
            Some("4.7.2.260525085"),
            "the comma repack suffix takes the main segment"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SDK/runtime directories are skipped wholesale (one SDKMAN java
    /// directory is hundreds of binaries); the whole ~/.cache and
    /// app-managed toolchains (Herd) likewise (per real-machine noise
    /// feedback)
    #[test]
    fn runtime_dirs_skipped() {
        let dir = std::env::temp_dir().join(format!("nt-cli-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sdkman = dir.join(".sdkman/candidates/java/current/bin");
        let rustup = dir.join(".rustup/toolchains/stable/bin");
        let flutter = dir.join("flutter/bin");
        let cache = dir.join(".cache/node/corepack/v1/pnpm/11.18.0/dist/node-gyp-bin");
        let herd = dir.join("Library/Application Support/Herd/bin");
        let mine = dir.join("mybin");
        for d in [&sdkman, &rustup, &flutter, &cache, &herd, &mine] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&sdkman, "jconsole");
        write_exec(&rustup, "rustc");
        write_exec(&flutter, "dart");
        write_exec(&cache, "node-gyp");
        write_exec(&cache, "node-gyp.cmd");
        write_exec(&herd, "herd");
        write_exec(&mine, "mytool");

        let path_env = format!(
            "{}:{}:{}:{}:{}:{}",
            sdkman.display(),
            rustup.display(),
            flutter.display(),
            cache.display(),
            herd.display(),
            mine.display()
        );
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        assert_eq!(
            raw.len(),
            1,
            "only tools in user-created directories are collected"
        );
        assert_eq!(raw[0].name, "mytool");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Other-app data-area prefix detection (purely lexical):
    /// Application Support / Containers / Group Containers hit;
    /// ~/Library/pnpm (PNPM_HOME) and ~/.local/bin must be preserved;
    /// home prefixes compare by component, `/Users/x-y` can't
    /// impersonate `/Users/x`
    #[test]
    fn is_other_app_data_dir_prefixes() {
        let home = Path::new("/Users/demo");
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Application Support/Herd/bin/"),
            home
        ));
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Application Support/Coursier/bin"),
            home
        ));
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Containers/com.example.app/Data/bin"),
            home
        ));
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Group Containers/group.com.example/bin"),
            home
        ));
        // Normal CLI directories that must be preserved: pnpm's global
        // bin lives in ~/Library/pnpm
        assert!(!is_other_app_data_dir(
            Path::new("/Users/demo/Library/pnpm"),
            home
        ));
        assert!(!is_other_app_data_dir(
            Path::new("/Users/demo/.local/bin"),
            home
        ));
        assert!(!is_other_app_data_dir(Path::new("/usr/bin"), home));
        // Prefix impersonation and someone else's home: no hit
        assert!(!is_other_app_data_dir(
            Path::new("/Users/demo-evil/Library/Application Support/x"),
            home
        ));
        assert!(!is_other_app_data_dir(
            Path::new("/Users/other/Library/Application Support/x"),
            home
        ));
    }

    /// Other-app data-area directories are skipped wholesale (before
    /// read_dir): host-app-integrated CLIs don't enter the manifest —
    /// under macOS 15+/26 TCC "app data" gating, enumerating these
    /// directories triggers the ""NoTerm" wants to access data from
    /// other apps" dialog (the Herd case). ~/Library/pnpm and
    /// ~/.local/bin are normal CLI directories and must be collected
    /// as usual
    #[test]
    fn other_app_data_dirs_skipped() {
        let home = std::env::temp_dir().join(format!("nt-cli-appdata-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let herd = home.join("Library/Application Support/Herd/bin");
        let container = home.join("Library/Containers/com.example.app/Data/bin");
        let group = home.join("Library/Group Containers/group.com.example/bin");
        let pnpm = home.join("Library/pnpm");
        let local = home.join(".local/bin");
        for d in [&herd, &container, &group, &pnpm, &local] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&herd, "herd");
        write_exec(&container, "container-tool");
        write_exec(&group, "group-tool");
        write_exec(&pnpm, "pnpm-cli");
        write_exec(&local, "mytool");

        let path_env = format!(
            "{}:{}:{}:{}:{}",
            herd.display(),
            container.display(),
            group.display(),
            pnpm.display(),
            local.display()
        );
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            &home.to_string_lossy(),
        );
        let mut names: Vec<&str> = raw.iter().map(|t| t.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["mytool", "pnpm-cli"],
            "app data areas skipped wholesale, normal CLI directories kept"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Project-local dependency directories (node_modules/.venv/venv)
    /// are skipped wholesale — they're dependencies of concrete
    /// projects, not global tools the user installed
    #[test]
    fn project_dep_dirs_skipped() {
        let dir = std::env::temp_dir().join(format!("nt-cli-projdep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let nm = dir.join("some-project/node_modules/.bin");
        let venv = dir.join("some-project/.venv/bin");
        let mine = dir.join("mybin");
        for d in [&nm, &venv, &mine] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&nm, "playwright");
        write_exec(&venv, "ruff");
        write_exec(&mine, "mytool");

        let path_env = format!("{}:{}:{}", nm.display(), venv.display(), mine.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        assert_eq!(
            raw.len(),
            1,
            "only tools in user-created directories are collected"
        );
        assert_eq!(raw[0].name, "mytool");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// cargo bin admits only `cargo install --list` hits (rustup shims
    /// filtered); npm global bin admits only manifest hits (node
    /// built-ins filtered)
    #[test]
    fn cargo_and_npm_bins_filtered_by_manifest() {
        let dir = std::env::temp_dir().join(format!("nt-cli-filter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cargo = dir.join("cargo-bin");
        let npm = dir.join("npm-bin");
        for d in [&cargo, &npm] {
            std::fs::create_dir_all(d).unwrap();
        }
        // rustup shims (not in the install list) share the directory
        // with user cargo-install tools
        write_exec(&cargo, "rustc");
        write_exec(&cargo, "cargo-tauri");
        // node built-ins (not in the npm manifest) share the directory
        // with user npm -g installs
        write_exec(&npm, "node");
        write_exec(&npm, "claude");

        let cargo_map = HashMap::from([(
            "cargo-tauri".to_string(),
            ("tauri-cli".to_string(), "2.11.0".to_string()),
        )]);
        let npm_map = HashMap::from([(
            "claude".to_string(),
            NpmGlobalEntry {
                package: "@scope/claude-code".to_string(),
                version: "2.1.0".to_string(),
            },
        )]);
        let path_env = format!("{}:{}", cargo.display(), npm.display());
        let raw = discover(&path_env, Some(&npm), &npm_map, &cargo, &cargo_map, "/h");
        assert_eq!(
            raw.len(),
            2,
            "shims and node built-ins filtered, manifest hits kept"
        );
        let ct = raw.iter().find(|t| t.name == "cargo-tauri").unwrap();
        assert_eq!(ct.source, CliSource::Cargo);
        assert_eq!(ct.package.as_deref(), Some("tauri-cli"));
        assert_eq!(ct.version.as_deref(), Some("2.11.0"));
        let cl = raw.iter().find(|t| t.name == "claude").unwrap();
        assert_eq!(cl.source, CliSource::Npm);
        assert_eq!(cl.package.as_deref(), Some("@scope/claude-code"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identity_key_uses_package_not_path() {
        let k1 = identity_key(
            CliSource::Npm,
            Some("@anthropic-ai/claude-code"),
            "claude",
            "/nvm/v24/bin/claude",
        );
        let k2 = identity_key(
            CliSource::Npm,
            Some("@anthropic-ai/claude-code"),
            "claude",
            "/nvm/v26/bin/claude",
        );
        assert_eq!(k1, k2, "an nvm version switch doesn't orphan the entry");
        let k3 = identity_key(CliSource::Standalone, None, "dws", "/x/.local/bin/dws");
        let k4 = identity_key(CliSource::Standalone, None, "dws", "/y/bin/dws");
        assert_ne!(
            k3, k4,
            "same-named standalone binaries distinguished by directory"
        );
    }

    #[test]
    fn pnpm_link_parses_plain_and_scoped() {
        // Regular package: .pnpm/<name>@<ver>
        assert_eq!(
            parse_pnpm_link(
                "/Users/u/Library/pnpm/global/5/.pnpm/prettier@3.6.2/node_modules/prettier/bin/prettier.cjs"
            ),
            Some(("prettier".into(), "3.6.2".into()))
        );
        // Scoped package encoding: _@scope+pkg@ver
        assert_eq!(
            parse_pnpm_link(
                "/Users/u/Library/pnpm/global/5/.pnpm/_@scope+claude-code@2.1.0/node_modules/@scope/claude-code/cli.js"
            ),
            Some(("@scope/claude-code".into(), "2.1.0".into()))
        );
        // Non-.pnpm targets (e.g. a symlink pointing elsewhere) not
        // recognized
        assert_eq!(parse_pnpm_link("/usr/local/bin/foo"), None);
    }

    #[test]
    fn bun_link_parses_and_reads_version() {
        let dir = std::env::temp_dir().join(format!("nt-cli-bun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = dir.join("install/global/node_modules/prettier");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"prettier","version":"3.6.2","bin":{"prettier":"bin/x.cjs"}}"#,
        )
        .unwrap();
        let target = pkg.join("bin/prettier.cjs").to_string_lossy().to_string();
        assert_eq!(parse_bun_link(&target), Some("prettier".into()));
        // The version is read from the package directory's
        // package.json (dependency sniffing deleted; only the version
        // semantics remain here)
        assert_eq!(
            bun_package_meta(&target),
            Some("3.6.2".into()),
            "the bun package directory's package.json version"
        );
        // A missing version field is just "version unknown" — no
        // panic, no guessing
        let nover = dir.join("install/global/node_modules/nover");
        std::fs::create_dir_all(&nover).unwrap();
        std::fs::write(nover.join("package.json"), r#"{"name":"nover"}"#).unwrap();
        let nover_target = nover.join("bin/x.js").to_string_lossy().to_string();
        assert_eq!(
            bun_package_meta(&nover_target),
            None,
            "version missing = version unknown"
        );
        // Scoped packages span two segments
        let scoped = dir
            .join("install/global/node_modules/@scope/cli/bin/x.js")
            .to_string_lossy()
            .to_string();
        assert_eq!(parse_bun_link(&scoped), Some("@scope/cli".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// pipx: symlinks point into a venv, package name/version read from
    /// pipx_metadata.json; non-pipx entries in `~/.local/bin` must fall
    /// to Standalone (no more blanket Pipx)
    #[test]
    fn pipx_symlinks_attributed_others_standalone() {
        let dir = std::env::temp_dir().join(format!("nt-cli-pipx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let venv = dir.join(".local/pipx/venvs/poethepoet/bin");
        let bin = dir.join(".local/bin");
        std::fs::create_dir_all(&venv).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            dir.join(".local/pipx/venvs/poethepoet/pipx_metadata.json"),
            r#"{"main_package":{"package":"poethepoet","package_version":"0.30.0"}}"#,
        )
        .unwrap();
        write_exec(&venv, "poe");
        #[cfg(unix)]
        std::os::unix::fs::symlink("../pipx/venvs/poethepoet/bin/poe", bin.join("poe")).unwrap();
        // A non-pipx binary in the same directory (manually
        // downloaded)
        write_exec(&bin, "mytool");

        let path_env = format!("{}", bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        let poe = raw.iter().find(|t| t.name == "poe").unwrap();
        assert_eq!(poe.source, CliSource::Pipx);
        assert_eq!(poe.package.as_deref(), Some("poethepoet"));
        assert_eq!(poe.version.as_deref(), Some("0.30.0"));
        let mt = raw.iter().find(|t| t.name == "mytool").unwrap();
        assert_eq!(
            mt.source,
            CliSource::Standalone,
            "non-pipx entries no longer mislabeled"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// pnpm/bun global bins: attribution by symlink target (decoupled
    /// from the containing directory)
    #[test]
    fn pnpm_and_bun_symlinks_attributed() {
        let dir = std::env::temp_dir().join(format!("nt-cli-pb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pnpm_store =
            dir.join("Library/pnpm/global/5/.pnpm/prettier@3.6.2/node_modules/prettier");
        let pnpm_bin = dir.join("Library/pnpm");
        let bun_pkg = dir.join(".bun/install/global/node_modules/biome");
        let bun_bin = dir.join(".bun/bin");
        for d in [
            pnpm_store.join("bin"),
            pnpm_bin.clone(),
            bun_pkg.clone(),
            bun_bin.clone(),
        ] {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(
            pnpm_store.join("package.json"),
            r#"{"name":"prettier","version":"3.6.2"}"#,
        )
        .unwrap();
        write_exec(&pnpm_store.join("bin"), "prettier");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "global/5/.pnpm/prettier@3.6.2/node_modules/prettier/bin/prettier",
            pnpm_bin.join("prettier"),
        )
        .unwrap();
        // The pnpm binary itself is a real file, not a symlink →
        // Standalone
        write_exec(&pnpm_bin, "pnpm");
        std::fs::write(
            bun_pkg.join("package.json"),
            r#"{"name":"biome","version":"2.2.0"}"#,
        )
        .unwrap();
        write_exec(&bun_pkg, "biome");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../install/global/node_modules/biome/biome",
            bun_bin.join("biome"),
        )
        .unwrap();

        let path_env = format!("{}:{}", pnpm_bin.display(), bun_bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        let pret = raw.iter().find(|t| t.name == "prettier").unwrap();
        assert_eq!(pret.source, CliSource::Pnpm);
        assert_eq!(pret.package.as_deref(), Some("prettier"));
        assert_eq!(pret.version.as_deref(), Some("3.6.2"));
        let biome = raw.iter().find(|t| t.name == "biome").unwrap();
        assert_eq!(biome.source, CliSource::Bun);
        assert_eq!(biome.version.as_deref(), Some("2.2.0"));
        let pnpm_self = raw.iter().find(|t| t.name == "pnpm").unwrap();
        assert_eq!(
            pnpm_self.source,
            CliSource::Standalone,
            "the pnpm binary itself isn't mislabeled"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn go_version_m_parses_and_maps_repo() {
        let text = "/Users/u/go/bin/gopls: go1.24.0\n\
                    path\tgolang.org/x/tools/gopls\n\
                    mod\tgolang.org/x/tools\tv0.17.0\th1:abc=\n\
                    dep\tgithub.com/x/y\tv1.0.0\th1:def=";
        assert_eq!(
            parse_go_version_m(text),
            Some(("golang.org/x/tools".into(), "0.17.0".into()))
        );
        // module path → repository URL (github maps directly;
        // golang.org doesn't parse, no guessing)
        assert_eq!(
            go_module_repo("github.com/jqlang/jq/v2").as_deref(),
            Some("https://github.com/jqlang/jq")
        );
        assert_eq!(go_module_repo("golang.org/x/tools"), None);
        assert_eq!(parse_go_version_m("no build info"), None);
    }

    /// Intranet GitLab: hosts with a `gitlab.` prefix are admitted;
    /// nested paths truncate to two segments as the repository root
    /// (real pas case: the module carries the in-repo subdirectory
    /// server/cmd/pas)
    #[test]
    fn go_module_repo_truncates_internal_gitlab_to_two_segments() {
        assert_eq!(
            go_module_repo("gitlab.alibaba-inc.com/polardb_paas/polar-agent-squad/server/cmd/pas")
                .as_deref(),
            Some("https://gitlab.alibaba-inc.com/polardb_paas/polar-agent-squad")
        );
        // Public gitlab.com naturally uses the two-segment repository
        // shape, unaffected by the truncation
        assert_eq!(
            go_module_repo("gitlab.com/gitlab-org/gitlab-runner").as_deref(),
            Some("https://gitlab.com/gitlab-org/gitlab-runner")
        );
        // Non-hosting hosts still rejected
        assert_eq!(go_module_repo("example.com/foo/bar"), None);
    }

    /// Pure-fs buildinfo parsing: magic + binary header (with NULs) +
    /// the path/mod text layout
    #[test]
    fn buildinfo_module_read_from_fake_binary() {
        let dir = std::env::temp_dir().join(format!("nt-cli-bi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut buf: Vec<u8> = vec![0u8; 64];
        buf.extend_from_slice(b"\xff Go buildinf:");
        buf.extend_from_slice(&[0, 0, 0, 16, 0, 0, 0, 0]); // binary header (pointers/flags)
        buf.extend_from_slice(b"go1.26.1\npath\ngitlab.example.com/group/repo/cmd/x\nmod\tgitlab.example.com/group/repo\t(devel)\n");
        let bin = dir.join("fakego");
        std::fs::write(&bin, &buf).unwrap();
        assert_eq!(
            read_go_buildinfo_module(bin.to_string_lossy().as_ref()).as_deref(),
            Some("gitlab.example.com/group/repo/cmd/x")
        );
        // A plain file without the magic → None
        let plain = dir.join("plain");
        std::fs::write(&plain, b"just a script, no go here").unwrap();
        assert_eq!(
            read_go_buildinfo_module(plain.to_string_lossy().as_ref()),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Streaming chunked scan: the magic hides after multiple 64KB
    /// read chunks and the module text straddles a chunk tail — the
    /// chunk-tail overlap and the "read more after the hit" must both
    /// catch it (regression lock for the whole-read → streaming
    /// rewrite)
    #[test]
    fn buildinfo_streaming_finds_magic_across_chunk_boundaries() {
        let dir = std::env::temp_dir().join(format!("nt-cli-bis-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 200KB prefix (spanning ≥3 read chunks) + magic + binary
        // header + module text
        let mut buf = vec![0u8; 200_000];
        buf.extend_from_slice(b"\xff Go buildinf:");
        buf.extend_from_slice(&[0, 0, 0, 16, 0, 0, 0, 0]);
        buf.extend_from_slice(b"go1.26.1\npath\ngitlab.example.com/group/repo\n");
        let far = dir.join("fargo");
        std::fs::write(&far, &buf).unwrap();
        assert_eq!(
            read_go_buildinfo_module(far.to_string_lossy().as_ref()).as_deref(),
            Some("gitlab.example.com/group/repo")
        );

        // The magic sits exactly astride the chunk boundary (overlap
        // window): the previous chunk's last 13 bytes are the magic
        // prefix
        let mut edge = vec![0u8; 64 * 1024 - 13];
        edge.extend_from_slice(b"\xff Go buildinf:");
        edge.extend_from_slice(&[0, 0, 0, 16, 0, 0, 0, 0]);
        edge.extend_from_slice(b"path\ngithub.com/o/r\n");
        let edgefile = dir.join("edgego");
        std::fs::write(&edgefile, &edge).unwrap();
        assert_eq!(
            read_go_buildinfo_module(edgefile.to_string_lossy().as_ref()).as_deref(),
            Some("github.com/o/r")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn npx_cache_collects_requested_packages_only() {
        let dir = std::env::temp_dir().join(format!("nt-cli-npx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let npx_root = dir.join(".npm/_npx");
        // Build the old cache first (earlier mtime), then the new one —
        // directory mtime is the sort key
        let old = npx_root.join("hash-old/node_modules/pas");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            npx_root.join("hash-old/package.json"),
            r#"{"dependencies":{"pas":"^0.3.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            old.join("package.json"),
            r#"{"name":"pas","version":"0.3.0","bin":{"pas":"x.js"}}"#,
        )
        .unwrap();

        let fresh = npx_root.join("hash-new/node_modules/pas");
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::create_dir_all(npx_root.join("hash-new/node_modules/.bin")).unwrap();
        std::fs::create_dir_all(npx_root.join("hash-new/node_modules/chalk")).unwrap();
        std::fs::write(
            npx_root.join("hash-new/package.json"),
            r#"{"dependencies":{"pas":"^0.4.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            fresh.join("package.json"),
            r#"{"name":"pas","version":"0.4.0","bin":{"pas":"bin/pas.js"}}"#,
        )
        .unwrap();
        // Transitive dependencies (chalk isn't declared in
        // dependencies) must be filtered out
        std::fs::write(
            npx_root.join("hash-new/node_modules/chalk/package.json"),
            r#"{"name":"chalk","version":"5.0.0"}}"#,
        )
        .unwrap();

        let home = dir.to_string_lossy().to_string();
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let tools = npx_cache_tools(&home, &empty_npm);
        assert_eq!(
            tools.len(),
            1,
            "transitive dependencies and old caches not collected"
        );
        let t = &tools[0];
        assert_eq!(t.name, "pas");
        assert_eq!(t.source, CliSource::Npx);
        assert_eq!(t.package.as_deref(), Some("pas"));
        assert_eq!(
            t.version.as_deref(),
            Some("0.4.0"),
            "same package takes the newest hash directory"
        );
        assert!(
            t.path.contains("_npx"),
            "the path points at the shim inside the cache"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Same-package dedup between the npx cache and the npm global
    /// (real-machine case: mysql-mcp-server with both a true npm-global
    /// and an npx-cache identity): cache entries whose package name is
    /// claimed by the global manifest aren't collected (scoped names by
    /// exact equality); npx-only packages unaffected
    #[test]
    fn npx_cache_skips_packages_claimed_by_npm_global() {
        let dir = std::env::temp_dir().join(format!("nt-cli-npxdup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let npx_root = dir.join(".npm/_npx");
        let mk_cache = |pkg: &str, version: &str| {
            // hash directory names contain no slashes (they're content
            // hashes; scoped names just use + as the joiner)
            let hash = format!("hash-{}", pkg.replace('/', "+"));
            let hash_dir = npx_root.join(&hash).join("node_modules");
            let pkg_dir = if let Some(rest) = pkg.strip_prefix('@') {
                let (scope, name) = rest.split_once('/').unwrap();
                hash_dir.join(scope).join(name)
            } else {
                hash_dir.join(pkg)
            };
            std::fs::create_dir_all(&pkg_dir).unwrap();
            std::fs::write(
                npx_root.join(&hash).join("package.json"),
                format!(r#"{{"dependencies":{{"{pkg}":"^{version}"}}}}"#),
            )
            .unwrap();
            std::fs::write(
                pkg_dir.join("package.json"),
                format!(
                    r#"{{"name":"{pkg}","version":"{version}","bin":{{"{}":"x.js"}}}}"#,
                    { pkg.rsplit('/').next().unwrap() }
                ),
            )
            .unwrap();
        };
        // mysql-mcp-server: a true npm-global entry coexisting with the
        // npx cache (the real-machine victim shape)
        mk_cache("mysql-mcp-server", "0.2.1");
        // Scoped same-name: global @scope/dup and cache @scope/dup
        // (filtered only on exact equality)
        mk_cache("@scope/dup", "1.0.0");
        // npx-only: absent from the global, must be collected as usual
        mk_cache("npx-only-tool", "3.1.4");
        // Adjacent scoped names not caught in the crossfire: the
        // global @scope/dup doesn't block the cache's @scope/dup-extra
        mk_cache("@scope/dup-extra", "0.9.0");

        let entry = |package: &str| NpmGlobalEntry {
            package: package.to_string(),
            version: "9.9.9".to_string(),
        };
        let npm_map = HashMap::from([
            ("mysql-mcp-server".to_string(), entry("mysql-mcp-server")),
            ("dup".to_string(), entry("@scope/dup")),
        ]);
        let home = dir.to_string_lossy().to_string();
        let mut tools = npx_cache_tools(&home, &npm_map);
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["dup-extra", "npx-only-tool"],
            "globally claimed packages (plain + scoped exact-equal) filtered, npx-only collected as usual"
        );
        assert!(
            tools.iter().all(|t| t.source == CliSource::Npx),
            "the filter applies only to npx cache entries"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// curl|sh pairing: attribution only when the repository tail
    /// contains the bin name and the time window matches
    #[test]
    fn script_matches_tool_by_repo_tail_and_time() {
        let mk = |name: &str, installed: Option<u64>| RawTool {
            name: name.into(),
            path: format!("/usr/local/bin/{name}"),
            source: CliSource::Standalone,
            package: None,
            bins: None,
            version: None,
            installed_at_ms: installed,
            attribution: None,
            repository: None,
            install_cmd: None,
            cask: false,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
        };
        let hit = |url: &str, at: Option<u64>| HistoryHit {
            target: String::new(),
            command: format!("curl -fsSL {url} | sh"),
            at_ms: at,
            script_repo: Some(url.to_string()),
        };
        // Name matches + time window agrees
        let birth = 1_758_000_000_000u64;
        assert!(script_matches_tool(
            &hit(
                "https://cnb.cool/tapd.cn/skills/tapd-cli/-/git/raw/main/install.sh",
                Some(birth - 60_000),
            ),
            &mk("tapd", Some(birth)),
        ));
        // Time window disagrees (install long after the command)
        assert!(!script_matches_tool(
            &hit(
                "https://cnb.cool/x/tapd-cli/-/raw/main/install.sh",
                Some(birth - 9 * 3_600_000),
            ),
            &mk("tapd", Some(birth)),
        ));
        // The repository tail doesn't contain the bin name
        assert!(!script_matches_tool(
            &hit("https://github.com/o/something-else", None),
            &mk("tapd", Some(birth)),
        ));
        // Names too short (<2) rejected
        assert!(!script_matches_tool(
            &hit("https://github.com/o/ax", None),
            &mk("a", Some(birth)),
        ));
    }

    #[test]
    fn npm_package_json_bins_collected() {
        let dir = std::env::temp_dir().join(format!("nt-cli-npm-{}", std::process::id()));
        let pkg_dir = dir.join("@scope/claude-code");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            r#"{"name":"@scope/claude-code","version":"2.1.263","bin":{"claude":"bin/claude.js","claude-alt":"bin/alt.js"}}"#,
        )
        .unwrap();
        let mut map = HashMap::new();
        collect_npm_package(&pkg_dir, &mut map);
        let entry = map.get("claude").unwrap();
        assert_eq!(entry.package, "@scope/claude-code");
        assert_eq!(entry.version, "2.1.263");
        assert!(map.contains_key("claude-alt"));
        // Node distribution built-ins (npm/corepack and their
        // name-borrowing bins) don't enter the manifest
        for builtin in ["npm", "corepack"] {
            let d = dir.join(builtin);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("package.json"),
                format!(
                    r#"{{"name":"{builtin}","version":"10.0.0","bin":{{"{builtin}":"x.js"}}}}"#
                ),
            )
            .unwrap();
            collect_npm_package(&d, &mut map);
        }
        assert!(!map.contains_key("npm"));
        assert!(!map.contains_key("corepack"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cargo_list_parses() {
        let text = "ripgrep v14.1.1:\n    rg\ntauri-cli v2.11.0:\n    cargo-tauri\n";
        let map = parse_cargo_install(text);
        assert_eq!(
            map.get("rg").unwrap(),
            &("ripgrep".to_string(), "14.1.1".to_string())
        );
        assert_eq!(
            map.get("cargo-tauri").unwrap(),
            &("tauri-cli".to_string(), "2.11.0".to_string())
        );
    }

    #[test]
    fn forensics_prefers_history_and_falls_back_to_npm_log() {
        let mut tool = RawTool {
            name: "agentsmesh".into(),
            path: "/bin/agentsmesh".into(),
            source: CliSource::Npm,
            package: Some("agentsmesh".into()),
            bins: None,
            version: None,
            installed_at_ms: None,
            attribution: None,
            repository: None,
            install_cmd: None,
            cask: false,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
        };
        let history = vec![HistoryHit {
            target: "agentsmesh".into(),
            command: "npm install -g agentsmesh".into(),
            at_ms: None,
            script_repo: None,
        }];
        let a = forensics(&tool, &history, &[]).unwrap();
        assert_eq!(a.kind, crate::cli::AttributionKind::Inferred);
        assert!(a.evidence.as_deref().unwrap().contains("npm install"));

        // History absent → npm logs testify
        let logs = vec![NpmLogHit {
            target: "agentsmesh".into(),
            at_ms: Some(1),
        }];
        tool.attribution = None;
        let b = forensics(&tool, &[], &logs).unwrap();
        assert!(b.evidence.as_deref().unwrap().contains("npm install log"));
        assert!(forensics(&tool, &[], &[]).is_none());
    }
}
