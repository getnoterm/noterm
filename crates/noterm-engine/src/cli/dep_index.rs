//! Tools×Projects dependency index: **one index, two consumption
//! directions** — the tool-side `used_by` (which registered projects
//! pulled it into local dependencies) and the project-side
//! `ProjectLocalTools` (which of a project's dependencies hit the global
//! manifest).
//!
//! **Pure fs reads** (read_dir / read_link / read_to_string), zero
//! network, zero subprocesses — the same discipline as the rest of the
//! scan pipeline. Two evidence sources:
//! - symlink targets in `node_modules/.bin/`: `../<pkg>/…` or
//!   `../@scope/pkg/…` (pnpm workspaces land in
//!   `.pnpm/<pkg>@<ver>/node_modules/<pkg>/…`; take the package-name
//!   segment after the **last** `node_modules` segment — nested
//!   dependencies work the same way). Non-symlinks / readlink failures /
//!   entries with no resolvable package name are skipped (honesty:
//!   better missing than guessed);
//! - `[dependencies]` / `[dev-dependencies]` declarations in `Cargo.toml`
//!   (text parsing; package name = the key; version constraints are not
//!   parsed. rename deps `{ package = "x" }` go by x).
//!
//! **Python .venv deferred** (out of MVP scope): a venv's script names ≠
//! package names; precise attribution would need dist-info
//! (`*.dist-info/METADATA` or `entry_points`), and the cost/noise ratio
//! isn't worth it — add an adapter in the `collect` family later if
//! needed.
//!
//! Matching rule: package names in the index match the global tool
//! manifest's `package` **exactly** (scoped names compare as a whole).
//! Trigger point: the tail of `run_cli_scan` (after agent_meta, before
//! apply_scan, attached to fresh and merged into the table in one go);
//! **recalculation after project add/remove/edit waits for the next
//! scan** — no real-time in MVP (a file watcher is beyond this round's
//! scope; this comment is the record). Performance: one directory
//! listing per project + a batch of readlinks + one Cargo.toml read,
//! milliseconds; `.bin` entry counts are capped
//! ([`MAX_BIN_ENTRIES`]) so malformed giant directories can't drag the
//! scan down.

use std::collections::HashMap;
use std::path::Path;

use super::{CliTool, ProjectLocalTools, UsedByProject};

/// Cap on `node_modules/.bin` entries per project: real projects top out
/// at a few hundred .bin entries; beyond that (malformed directories /
/// poisoned giant ones) truncate — the index is best-effort auxiliary
/// data, not worth carrying a scan long tail for
const MAX_BIN_ENTRIES: usize = 1000;

/// Project-side index source: (project id, project name, project root)
pub type ProjectRef = (String, String, String);

/// Dependency index: package name → projects (id, name) using it
/// (returned in deterministic sorted order)
pub type DepIndex = HashMap<String, Vec<(String, String)>>;

/// Build the index: scan each registered project directory's
/// `node_modules/.bin` symlinks and `Cargo.toml` declarations. Missing
/// directory/file = no evidence for that project, skipped quietly
pub fn build(projects: &[ProjectRef]) -> DepIndex {
    let mut index: DepIndex = HashMap::new();
    for (id, name, path) in projects {
        let root = Path::new(path.as_str());
        if root.as_os_str().is_empty() {
            continue;
        }
        collect_bin_links(
            &root.join("node_modules").join(".bin"),
            id,
            name,
            &mut index,
        );
        collect_cargo_deps(&root.join("Cargo.toml"), id, name, &mut index);
    }
    // Determinism: HashMap iteration order is random; snapshot output
    // cannot depend on luck
    for projects in index.values_mut() {
        projects.sort();
        projects.dedup();
    }
    index
}

/// Tool-side mounting: index package names exactly matching the tool's
/// `package` → `used_by` carries the project's (id, name) — **the id is
/// the jump key** (project names collide and change, ids are stable; the
/// frontend resolves cross-domain jumps by id, name is display-only),
/// deduplicated in display-name order. **The whole list is overwritten
/// each round** (None is also a legal new value — same non-keeping
/// semantics as agent_meta: keeping a stale project after the dependency
/// was uninstalled would be lying)
pub fn mount_used_by(tools: &mut HashMap<String, CliTool>, index: &DepIndex) {
    for t in tools.values_mut() {
        t.used_by = t
            .package
            .as_deref()
            .and_then(|p| index.get(p))
            .filter(|ps| !ps.is_empty())
            .map(|ps| {
                let mut refs: Vec<UsedByProject> = ps
                    .iter()
                    .map(|(id, name)| UsedByProject::Project {
                        id: id.clone(),
                        name: name.clone(),
                    })
                    .collect();
                // Name order (code-point order — determinism over locale
                // sorting), ties broken by id
                refs.sort_by(|a, b| a.name().cmp(b.name()).then_with(|| id_of(a).cmp(id_of(b))));
                refs.dedup();
                refs
            });
    }
}

/// Sorting key for an entry (works for both untagged shapes; the Name
/// shape only has a name, which serves as its id)
fn id_of(r: &UsedByProject) -> &str {
    match r {
        UsedByProject::Project { id, .. } => id,
        UsedByProject::Name(name) => name,
    }
}

/// Project-side view: tools from each project's dependencies that hit
/// the global manifest ((identity key, display name), name-ordered).
/// Only projects with hits are produced — an absent list means "not
/// found", not "checked and none"; the frontend renders only when there
/// is a value
pub fn project_tools(
    tools: &HashMap<String, CliTool>,
    projects: &[ProjectRef],
    index: &DepIndex,
) -> Vec<ProjectLocalTools> {
    // package name → matched tools (all admitted when the same package
    // has multiple identities — one npm-global and one npx-cache entry is
    // the scan layer's normal state; ownership judgment is left to the
    // presentation layer)
    let mut by_package: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for t in tools.values() {
        if let Some(pkg) = t.package.as_deref() {
            by_package
                .entry(pkg)
                .or_default()
                .push((t.key.as_str(), t.name.as_str()));
        }
    }
    let mut out = Vec::new();
    for (id, name, _) in projects {
        let mut hits: Vec<(String, String)> = Vec::new();
        for (pkg, users) in index {
            if !users.iter().any(|(pid, _)| pid == id) {
                continue;
            }
            if let Some(matched) = by_package.get(pkg.as_str()) {
                for (key, tool_name) in matched {
                    hits.push((key.to_string(), tool_name.to_string()));
                }
            }
        }
        if hits.is_empty() {
            continue;
        }
        hits.sort();
        hits.dedup();
        out.push(ProjectLocalTools {
            project_id: id.clone(),
            project_name: name.clone(),
            tools: hits,
        });
    }
    out
}

/// One-stop wiring (synchronous composition, for tests and lightweight
/// callers; run_cli_scan calls build / mount_used_by / project_tools
/// step-by-step to pack the big fs reads into spawn_blocking)
pub fn attach(
    tools: &mut HashMap<String, CliTool>,
    projects: &[ProjectRef],
) -> Vec<ProjectLocalTools> {
    let index = build(projects);
    mount_used_by(tools, &index);
    project_tools(tools, projects, &index)
}

/// `node_modules/.bin` entry → package name inside the symlink target.
/// Relative symlinks resolve against `.bin` (`../<pkg>/…`); after
/// lexical path normalization (folding `..`), take the **last**
/// `node_modules` segment — direct installs point back at a same-level
/// package, while pnpm's virtual store nests dependencies where only the
/// last `node_modules` sits next to the real package directory.
fn collect_bin_links(bin_dir: &Path, id: &str, name: &str, index: &mut DepIndex) {
    let Ok(entries) = std::fs::read_dir(bin_dir) else {
        return; // no node_modules/.bin = no JS dependency evidence for this project
    };
    for entry in entries.flatten().take(MAX_BIN_ENTRIES) {
        // Symlinks only: bins installed by npm/pnpm/yarn are always
        // symlinks; regular files (manually placed scripts) have unclear
        // ownership — skipped, not guessed
        let Ok(link) = std::fs::read_link(entry.path()) else {
            continue;
        };
        let resolved = if link.is_absolute() {
            link
        } else {
            bin_dir.join(link)
        };
        let Some(pkg) = package_of_link(&resolved) else {
            continue;
        };
        index
            .entry(pkg)
            .or_default()
            .push((id.to_string(), name.to_string()));
    }
}

/// Symlink target path → package name (node_modules convention: `@scope`
/// spans two segments). Normalization only folds `.`/`..` (no filesystem
/// symlink resolution — the package name only cares about path shape)
fn package_of_link(resolved: &Path) -> Option<String> {
    let segs = normalize_segments(resolved);
    let idx = segs.iter().rposition(|s| s == "node_modules")?;
    package_after(&segs[idx + 1..])
}

/// Segments after `node_modules` → package name (a leading `@scope`
/// consumes two segments; dot-prefixed hidden segments are not package
/// directories)
fn package_after(rest: &[String]) -> Option<String> {
    let first = rest.first()?;
    if first.is_empty() || first.starts_with('.') {
        return None;
    }
    if let Some(scope) = first.strip_prefix('@') {
        if scope.is_empty() {
            return None;
        }
        let pkg = rest.get(1)?;
        if pkg.is_empty() || pkg.starts_with('.') {
            return None;
        }
        Some(format!("{first}/{pkg}"))
    } else {
        Some(first.clone())
    }
}

/// Lexical path normalization (drop `CurDir`, pop one segment for
/// `ParentDir`; no symlink resolution)
fn normalize_segments(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in path.components() {
        match c {
            std::path::Component::Normal(s) => out.push(s.to_string_lossy().to_string()),
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// Index the keys of `Cargo.toml`'s `[dependencies]` /
/// `[dev-dependencies]` (text parsing; version constraints are not
/// parsed. rename deps `{ package = "x" }` go by x — that is the
/// registry name; the key is just a local alias). Subsection shapes
/// (`[dependencies.foo]`) and other sections are not admitted: MVP
/// covers the mainstream shapes, better fewer than wrong.
///
/// **Multi-line inline tables**: `x = { version = "1",\n
/// features = ["derive"] }` is legal TOML, and the continuation line
/// `features = …` is not a new key — the parser tracks brace depth
/// (TOML arrays have no braces; only inline-table `{`/`}` need
/// counting); lines at depth >0 are continuations, skipped wholesale
/// with only the depth updated, producing no fake
/// "features"/"default-features" keys
fn collect_cargo_deps(cargo_toml: &Path, id: &str, name: &str, index: &mut DepIndex) {
    let Ok(text) = std::fs::read_to_string(cargo_toml) else {
        return; // no Cargo.toml = no Rust dependency evidence for this project
    };
    let mut in_deps = false;
    let mut brace_depth: u32 = 0;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_deps = matches!(inner.trim(), "dependencies" | "dev-dependencies");
            // A section header can never sit inside an inline table (in
            // legal TOML): reset the depth in passing so malformed input
            // (an unclosed `{` spanning sections) can't swallow the rest
            // of the file
            brace_depth = 0;
            continue;
        }
        if !in_deps {
            continue;
        }
        if brace_depth > 0 {
            // The previous line's `{` is unclosed → this line is an
            // inline-table continuation: not a new key, only track depth
            brace_depth = next_brace_depth(brace_depth, line);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        if key.is_empty() {
            continue;
        }
        // rename dep: package = "real name" in the value wins
        let pkg = inline_package_name(value).unwrap_or_else(|| key.to_string());
        index
            .entry(pkg)
            .or_default()
            .push((id.to_string(), name.to_string()));
        // Brace state of this line's value: an unclosed `{ … ,` → depth
        // 1, continuation starts on the next line
        brace_depth = next_brace_depth(0, line);
    }
}

/// Brace-depth advance (TOML arrays have no braces; count only
/// inline-table `{`/`}`); clamped at 0 — a stray `}` never produces
/// negative depth (subsequent `key =` lines parse normally)
fn next_brace_depth(depth: u32, line: &str) -> u32 {
    let delta: i64 = line.chars().fold(0i64, |d, c| match c {
        '{' => d + 1,
        '}' => d - 1,
        _ => d,
    });
    (depth as i64 + delta).max(0) as u32
}

/// `package = "x"` inside an inline-table value → x (the real registry
/// name of a rename dependency)
fn inline_package_name(value: &str) -> Option<String> {
    let idx = value.find("package")?;
    let after = value[idx + "package".len()..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let quoted = after.strip_prefix('"')?;
    let end = quoted.find('"')?;
    let name = &quoted[..end];
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Test convenience: place a (relative) symlink target under `.bin`
#[cfg(test)]
pub(crate) fn test_symlink(bin_dir: &Path, bin_name: &str, target: &str) {
    use std::os::unix::fs::symlink;
    std::fs::create_dir_all(bin_dir).unwrap();
    symlink(target, bin_dir.join(bin_name)).unwrap();
}

/// Test convenience: temp project directory
#[cfg(test)]
pub(crate) fn temp_project(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("nt-dep-index-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    /// .bin symlink shape matrix: plain relative link / two-segment
    /// scoped / pnpm virtual-store nesting / regular file (non-symlink)
    /// skipped / absolute link / unresolvable package name (weird link
    /// pointing at .bin's own level) skipped
    #[test]
    fn bin_links_resolve_package_names() {
        let dir = temp_project("bin");
        let bin = dir.join("node_modules").join(".bin");
        test_symlink(&bin, "esbuild", "../esbuild/bin/esbuild");
        test_symlink(&bin, "claude", "../@anthropic-ai/claude-code/cli.js");
        // pnpm virtual store (project node_modules points into .pnpm):
        // nested node_modules; only the last node_modules segment is
        // adjacent to the real package
        test_symlink(
            &bin,
            "vite",
            "../../.pnpm/vite@5.0.0/node_modules/vite/bin/vite.js",
        );
        // Absolute target
        test_symlink(&bin, "abs", "/x/y/node_modules/tapd-cli/bin/tapd");
        // Regular file (non-symlink): unclear ownership, skipped
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("plain"), "#!/bin/sh\n").unwrap();
        // Target without a package-name segment (points back at a file
        // next to .bin)
        test_symlink(&bin, "weird", "./plain");

        let mut index = DepIndex::new();
        collect_bin_links(&bin, "p1", "Project One", &mut index);
        assert_eq!(
            index.get("esbuild").map(|v| v.as_slice()),
            Some(&[("p1".to_string(), "Project One".to_string())][..])
        );
        assert!(index.contains_key("@anthropic-ai/claude-code"));
        assert!(
            index.contains_key("vite"),
            "pnpm nested store resolves the package name"
        );
        assert!(index.contains_key("tapd-cli"));
        assert!(
            !index.contains_key("plain"),
            "non-symlinks and nameless links are not guessed at"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cargo.toml declaration parsing: main/dev tables enter the index,
    /// rename deps take the real package name, other sections and
    /// comments are not admitted
    #[test]
    fn cargo_toml_deps_parse() {
        let dir = temp_project("cargo");
        std::fs::write(
            dir.join("Cargo.toml"),
            r#"
[package]
name = "demo"
version = "0.1.0"

[dependencies]
ripgrep = "14.1"
tauri = { version = "2", features = ["macos-private-api"] }
alias = { version = "1", package = "real-name" } # renamed dependency

[dev-dependencies]
pretty_assertions = "1"

[workspace]
members = []
"#,
        )
        .unwrap();
        let mut index = DepIndex::new();
        collect_cargo_deps(&dir.join("Cargo.toml"), "p2", "Rust Project", &mut index);
        for pkg in ["ripgrep", "tauri", "real-name", "pretty_assertions"] {
            assert!(index.contains_key(pkg), "missing {pkg}");
        }
        assert!(
            !index.contains_key("alias"),
            "rename dep takes the real package name"
        );
        assert!(
            !index.contains_key("demo"),
            "package.name does not enter the dependency index"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Multi-line inline tables (regression lock): the continuation line
    /// of `{ version = "1",\n features = … }` is not a new key — lines at
    /// brace depth >0 are skipped wholesale, producing no fake
    /// "features"/"default-features" keys; the line after the closing
    /// brace parses normally
    #[test]
    fn cargo_toml_multiline_inline_table_continuation() {
        let dir = temp_project("cargo-ml");
        std::fs::write(
            dir.join("Cargo.toml"),
            r#"
[dependencies]
serde = { version = "1",
    features = ["derive"] }
tauri = { version = "2",
    default-features = false,
    features = ["macos-private-api"] }
clap = "4"

[dev-dependencies]
pretty_assertions = { version = "1",
    default-features = false }
"#,
        )
        .unwrap();
        let mut index = DepIndex::new();
        collect_cargo_deps(
            &dir.join("Cargo.toml"),
            "p3",
            "Multiline Project",
            &mut index,
        );
        for pkg in ["serde", "tauri", "clap", "pretty_assertions"] {
            assert!(index.contains_key(pkg), "missing {pkg}");
        }
        for fake in ["features", "default-features"] {
            assert!(
                !index.contains_key(fake),
                "continuation lines produce no fake key {fake}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// build's absent-directory path: projects without node_modules/
    /// Cargo.toml are skipped quietly
    #[test]
    fn build_skips_projects_without_evidence() {
        let dir = temp_project("empty");
        let index = build(&[(
            "p".into(),
            "Empty".into(),
            dir.to_string_lossy().to_string(),
        )]);
        assert!(index.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// .bin entry cap: malformed giant directories truncate at
    /// MAX_BIN_ENTRIES
    #[test]
    fn bin_entries_are_capped() {
        let dir = temp_project("cap");
        let bin = dir.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        for i in 0..MAX_BIN_ENTRIES + 200 {
            test_symlink(&bin, &format!("tool{i}"), "../never-scanned/bin/x");
        }
        let mut index = DepIndex::new();
        collect_bin_links(&bin, "p", "P", &mut index);
        let total: usize = index.values().map(|v| v.len()).sum();
        assert_eq!(total, MAX_BIN_ENTRIES, "entry count truncated at the cap");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Full chain (attach): one project merging multiple evidence
    /// sources, multiple projects sharing one package, the shape of the
    /// two-way mounting (tool-side assertions live in mod.rs's
    /// engine-level tests)
    #[test]
    fn attach_combines_evidence_sources() {
        let web = temp_project("web");
        test_symlink(
            &web.join("node_modules").join(".bin"),
            "esbuild",
            "../esbuild/bin/esbuild",
        );
        std::fs::write(web.join("Cargo.toml"), "[dependencies]\nripgrep = \"14\"\n").unwrap();
        let rust = temp_project("rust");
        std::fs::write(
            rust.join("Cargo.toml"),
            "[dependencies]\nripgrep = \"14\"\n",
        )
        .unwrap();
        let projects = vec![
            (
                "web".into(),
                "Frontend".into(),
                web.to_string_lossy().to_string(),
            ),
            (
                "rust".into(),
                "Server".into(),
                rust.to_string_lossy().to_string(),
            ),
        ];

        let index = build(&projects);
        // ripgrep declared by two projects: two entries in the project
        // list; esbuild only in the frontend one
        let rg = index.get("ripgrep").unwrap();
        assert_eq!(rg.len(), 2);
        assert!(rg.contains(&("web".into(), "Frontend".into())));
        assert!(rg.contains(&("rust".into(), "Server".into())));
        assert_eq!(index.get("esbuild").unwrap().len(), 1);

        let mut tools = HashMap::from([(
            "cargo:ripgrep:rg".to_string(),
            CliTool {
                package: Some("ripgrep".into()),
                ..test_tool("cargo:ripgrep:rg", "rg")
            },
        )]);
        let local = attach(&mut tools, &projects);
        assert_eq!(
            tools["cargo:ripgrep:rg"].used_by,
            Some(vec![
                UsedByProject::Project {
                    id: "web".into(),
                    name: "Frontend".into()
                },
                UsedByProject::Project {
                    id: "rust".into(),
                    name: "Server".into()
                },
            ]),
            "used_by in name order (code-point order — determinism over locale sorting), carrying the stable id"
        );
        // Both projects hit rg; esbuild has no global-manifest entry and
        // never appears on the project side
        assert_eq!(local.len(), 2);
        for p in &local {
            assert_eq!(p.tools.len(), 1);
            assert_eq!(p.tools[0].1, "rg");
        }
        let _ = std::fs::remove_dir_all(&web);
        let _ = std::fs::remove_dir_all(&rust);
    }

    fn test_tool(key: &str, name: &str) -> CliTool {
        CliTool {
            key: key.into(),
            name: name.into(),
            path: format!("/bin/{name}"),
            source: super::super::CliSource::Cargo,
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
            attribution: super::super::Attribution::unknown(),
        }
    }
}
