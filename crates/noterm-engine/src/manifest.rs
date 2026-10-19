//! Project manifest detection: infer a launch command from a project
//! directory's manifest/entry files, feeding the auto-prefill of the "open
//! existing project" flow (product doc, module B: auto-detection
//! templates).
//!
//! Principle: only confident inferences — return None when detection fails
//! and leave it to the user to fill in; never guess a command that is
//! probably wrong. Results carry the source file name so the UI can label
//! them "detected from xx, editable".

use std::path::Path;

/// Detection result: prefilled command + source manifest/entry file name
/// (for the UI label) + hit directory ("." means the queried directory
/// itself; when probing inside a container directory it is the matched
/// child's name) + directory stacks
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DetectedCommand {
    pub command: String,
    pub source: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stacks: Vec<crate::stacks::StackInfo>,
    pub dir: String,
    /// Description from the manifest (package.json description /
    /// Cargo.toml description; falls back to the package name), used to
    /// prefill the note
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl DetectedCommand {
    fn new(command: &str, source: &str) -> Self {
        Self {
            command: command.to_string(),
            source: source.to_string(),
            stacks: Vec::new(),
            dir: ".".to_string(),
            note: String::new(),
        }
    }

    /// Hit while probing inside a container directory: rewrite the hit
    /// directory to the child's name
    fn in_subdir(mut self, name: &str) -> Self {
        self.dir = name.to_string();
        self
    }

    /// Attach the directory's stacks (same entry point as command
    /// detection, one-stop for the UI)
    pub fn with_stacks(mut self, dir: &Path) -> Self {
        self.stacks = crate::stacks::detect_stacks(dir);
        self
    }
}

/// Infer a launch command from a directory (the directory itself only, no
/// descent into children). Priority: package.json > Cargo.toml > compose >
/// Node/Python single entry. Container directories (collections of
/// subprojects) are left to [`detect_subprojects`]; the user picks what to
/// import.
pub fn detect_command(dir: &Path) -> Option<DetectedCommand> {
    if !dir.is_dir() {
        return None;
    }
    detect_chain(dir).map(|d| d.with_stacks(dir))
}

fn detect_chain(dir: &Path) -> Option<DetectedCommand> {
    detect_package_json(dir)
        .or_else(|| detect_cargo(dir))
        .or_else(|| detect_compose(dir))
        .or_else(|| detect_node_entry(dir))
        .or_else(|| detect_python(dir))
}

/// Enumerate subprojects of a container directory: scan one level of direct
/// children only, run the detection rules on each, and return every
/// runnable candidate (with its relative directory name and its own
/// stacks), sorted by name. All hits are returned as-is — the choice
/// belongs to the user, not the detector.
pub fn detect_subprojects(dir: &Path) -> Vec<DetectedCommand> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut hits: Vec<DetectedCommand> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|child| child.is_dir())
        .filter_map(|child| {
            let name = child.file_name()?.to_string_lossy().to_string();
            detect_chain(&child).map(|d| d.in_subdir(&name).with_stacks(&child))
        })
        .collect();
    hits.sort_by(|a, b| a.dir.cmp(&b.dir));
    hits
}

/// package.json: dev is the most common local development entry, falling
/// back to start when absent; the package manager is decided by lockfile
/// (pnpm/yarn/bun), defaulting back to npm without one. Library projects
/// (no dev/start scripts) are not guessed — handed back to later rules or
/// the user.
fn detect_package_json(dir: &Path) -> Option<DetectedCommand> {
    let raw = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let scripts = value.get("scripts")?;

    let pm = if dir.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if dir.join("yarn.lock").is_file() {
        "yarn"
    } else if dir.join("bun.lockb").is_file() || dir.join("bun.lock").is_file() {
        "bun"
    } else {
        "npm"
    };

    // Note prefill: manifest description first, falling back to the
    // package name (user rule: take the project name when no description)
    let note = value
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .or_else(|| {
            value
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();

    let build = |cmd: String| {
        let mut d = DetectedCommand::new(&cmd, "package.json");
        d.note = note.clone();
        d
    };
    if scripts.get("dev").is_some() {
        return Some(build(format!("{pm} run dev")));
    }
    if scripts.get("start").is_some() {
        return Some(build(format!("{pm} start")));
    }
    None
}

fn detect_cargo(dir: &Path) -> Option<DetectedCommand> {
    let raw = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    // Lightweight scan of [package] name/description (no TOML dependency;
    // only line-style `key = "value"` pairs, stopping at the next section)
    let mut name = String::new();
    let mut note = String::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            // [package] itself doesn't stop the scan; the next section
            // (e.g. [dependencies]) does
            if t != "[package]" {
                break;
            }
        }
        if let Some(rest) = t
            .strip_prefix("name")
            .map(str::trim)
            .and_then(|r| r.strip_prefix('='))
        {
            let v = rest.trim().trim_matches('"');
            if !v.is_empty() && name.is_empty() {
                name = v.to_string();
            }
        }
        if let Some(rest) = t
            .strip_prefix("description")
            .map(str::trim)
            .and_then(|r| r.strip_prefix('='))
        {
            let v = rest.trim().trim_matches('"');
            if !v.is_empty() && note.is_empty() {
                note = v.to_string();
            }
        }
    }
    let mut d = DetectedCommand::new("cargo run", "Cargo.toml");
    if note.is_empty() {
        note = name;
    }
    d.note = note;
    Some(d)
}

fn detect_compose(dir: &Path) -> Option<DetectedCommand> {
    const NAMES: &[&str] = &[
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ];
    let source = NAMES.iter().find(|n| dir.join(n).is_file()).copied()?;
    Some(DetectedCommand::new("docker compose up", source))
}

/// Node single-entry fallback: bare node services without a package.json
/// (the server.js convention). Symmetric with the Python main.py/app.py
/// fallbacks — only entry files that actually exist count; arguments are
/// never guessed.
fn detect_node_entry(dir: &Path) -> Option<DetectedCommand> {
    dir.join("server.js")
        .is_file()
        .then(|| DetectedCommand::new("node server.js", "server.js"))
}

/// Python entry conventions: Django (manage.py) first, other common
/// single-entry scripts as fallbacks. requirements.txt / pyproject.toml
/// only prove it's a Python project — they imply no launch command and are
/// not sufficient on their own.
fn detect_python(dir: &Path) -> Option<DetectedCommand> {
    let (entry, command) = if dir.join("manage.py").is_file() {
        ("manage.py", "python3 manage.py runserver")
    } else if dir.join("main.py").is_file() {
        ("main.py", "python3 main.py")
    } else if dir.join("app.py").is_file() {
        ("app.py", "python3 app.py")
    } else {
        return None;
    };
    Some(DetectedCommand::new(command, entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static DIR_SEQ: AtomicU32 = AtomicU32::new(0);

    /// Per-test temp directory (not cleaned up; left to the system tmp
    /// sweeper)
    fn tempdir(tag: &str) -> PathBuf {
        let n = DIR_SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("noterm-manifest-{}-{tag}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, name: &str, content: &str) {
        std::fs::write(dir.join(name), content).unwrap();
    }

    #[test]
    fn dev_script_with_lockfile_picks_package_manager() {
        let dir = tempdir("pnpm-dev");
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&dir, "pnpm-lock.yaml", "");
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.command, "pnpm run dev");
        assert_eq!(d.source, "package.json");
    }

    #[test]
    fn start_script_fallback_defaults_to_npm() {
        let dir = tempdir("npm-start");
        write(
            &dir,
            "package.json",
            r#"{"scripts":{"start":"node app.js"}}"#,
        );
        assert_eq!(detect_command(&dir).unwrap().command, "npm start");
    }

    #[test]
    fn yarn_bun_lockfiles_recognized() {
        let dir = tempdir("bun");
        write(&dir, "package.json", r#"{"scripts":{"dev":"next dev"}}"#);
        write(&dir, "bun.lock", "");
        assert_eq!(detect_command(&dir).unwrap().command, "bun run dev");

        let dir = tempdir("yarn");
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&dir, "yarn.lock", "");
        assert_eq!(detect_command(&dir).unwrap().command, "yarn run dev");
    }

    #[test]
    fn library_without_dev_or_start_is_not_guessed() {
        let dir = tempdir("npm-lib");
        write(&dir, "package.json", r#"{"scripts":{"build":"tsc"}}"#);
        assert!(detect_command(&dir).is_none());
    }

    #[test]
    fn cargo_and_compose_and_python_entries() {
        let dir = tempdir("cargo");
        write(&dir, "Cargo.toml", "[package]\nname = \"x\"");
        assert_eq!(detect_command(&dir).unwrap().command, "cargo run");

        let dir = tempdir("compose");
        write(&dir, "docker-compose.yml", "services: {}");
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.command, "docker compose up");
        assert_eq!(d.source, "docker-compose.yml");

        let dir = tempdir("django");
        write(&dir, "manage.py", "");
        write(&dir, "requirements.txt", "");
        assert_eq!(
            detect_command(&dir).unwrap().command,
            "python3 manage.py runserver"
        );

        let dir = tempdir("fastapi");
        write(&dir, "main.py", "");
        assert_eq!(detect_command(&dir).unwrap().source, "main.py");
    }

    #[test]
    fn package_json_wins_over_other_manifests() {
        let dir = tempdir("mixed");
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&dir, "Cargo.toml", "[package]\nname = \"x\"");
        write(&dir, "main.py", "");
        assert_eq!(detect_command(&dir).unwrap().command, "npm run dev");
    }

    #[test]
    fn note_prefers_description_falls_back_to_pkg_name() {
        let dir = tempdir("note-desc");
        write(
            &dir,
            "package.json",
            r#"{"name":"my-app","description":"A demo app","scripts":{"dev":"vite"}}"#,
        );
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.note, "A demo app");

        // No description: fall back to the package name
        let dir = tempdir("note-name");
        write(
            &dir,
            "package.json",
            r#"{"name":"my-app","scripts":{"dev":"vite"}}"#,
        );
        assert_eq!(detect_command(&dir).unwrap().note, "my-app");
    }

    #[test]
    fn cargo_note_from_package_section_only() {
        let dir = tempdir("cargo-note");
        write(
            &dir,
            "Cargo.toml",
            "[package]\nname = \"tailr\"\ndescription = \"tail something\"\n\n[dependencies]\nserde = \"1\"",
        );
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.command, "cargo run");
        assert_eq!(d.note, "tail something");
    }

    #[test]
    fn subprojects_carry_note() {
        let dir = tempdir("container-note");
        let child = dir.join("pkg-a");
        std::fs::create_dir_all(&child).unwrap();
        write(
            &child,
            "package.json",
            r#"{"name":"pkg-a","description":"demo package","scripts":{"dev":"vite"}}"#,
        );
        let subs = detect_subprojects(&dir);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].note, "demo package");
    }

    #[test]
    fn missing_dir_or_empty_dir_is_none() {
        assert!(detect_command(Path::new("/nonexistent-noterm-xyz")).is_none());
        assert!(detect_command(&tempdir("empty")).is_none());
    }

    #[test]
    fn subprojects_listed_one_level_with_dir_and_sorted() {
        let dir = tempdir("container");
        let a = dir.join("beta-app");
        let b = dir.join("alpha-rs");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        write(&a, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&a, "pnpm-lock.yaml", "");
        write(&b, "Cargo.toml", "[package]\nname = \"x\"");

        let subs = detect_subprojects(&dir);
        assert_eq!(subs.len(), 2);
        // Sorted by name, each carrying its relative directory name and
        // its own stacks
        assert_eq!(subs[0].dir, "alpha-rs");
        assert_eq!(subs[0].command, "cargo run");
        assert_eq!(subs[1].dir, "beta-app");
        assert_eq!(subs[1].command, "pnpm run dev");
        assert!(subs[1].stacks.iter().any(|s| s.name == "Node.js"));
    }

    #[test]
    fn subprojects_skip_unrecognizable_children_and_root_detect_stays_root_only() {
        let dir = tempdir("mixed-container");
        let ok = dir.join("talk-demo");
        let junk = dir.join("static-pages");
        std::fs::create_dir_all(&ok).unwrap();
        std::fs::create_dir_all(&junk).unwrap();
        write(&ok, "server.js", "http.createServer()");
        // No descent when the root itself has a manifest: the root is
        // detected, not the children
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);

        assert_eq!(detect_command(&dir).unwrap().command, "npm run dev");
        let subs = detect_subprojects(&dir);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].dir, "talk-demo");
        assert_eq!(subs[0].command, "node server.js");
    }
}
