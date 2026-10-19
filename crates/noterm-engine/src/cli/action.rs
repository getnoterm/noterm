//! CLI tool actions (phase 2): command construction and execution for
//! update / uninstall.
//!
//! Hard rule (product design doc §8): actions have a **GUI-only entry** —
//! no MCP, no HTTP write endpoint, to stop a prompt-injected Agent from
//! silently modifying the system. Command construction is a pure function
//! (this file); execution goes through the engine's tokio::process (the
//! user's real PATH is injected, same chain as launch_session).
//!
//! Only sources with clear package semantics are covered (brew/npm/cargo);
//! pipx/go/standalone have no uniform upgrade channel (pipx upgrades go
//! through each tool's venv, go install must be re-run) — return None, the
//! UI shows no action button, honestly saying "unsupported" instead of
//! guessing a command. npx cache entries are an exception: update only,
//! never uninstall — `npx -y pkg@latest` resolves the new version into a
//! new _npx hash directory (the scan picks the latest directory, which
//! makes it effective), but deleting cache directories is fs surgery
//! (`npm cache clean` is the proper tool), so no uninstall command.
//! (The jconsole incident lesson still holds: never run arbitrary commands
//! against unknown binaries.)

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;

use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, SemaphorePermit};

use super::CliSource;

/// Supported actions. Remove = deleting a standalone tool (Trash
/// semantics, see [`trash_command`]) — it bypasses package managers, and
/// [`action_command`] is always None for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliAction {
    Update,
    Uninstall,
    Remove,
}

impl CliAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Uninstall => "uninstall",
            Self::Remove => "remove",
        }
    }
}

/// A package-manager command to be executed (pure data, not executed)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionCommand {
    pub program: String,
    pub args: Vec<String>,
}

/// Build an action command by source; None = the source doesn't support
/// the action. `cask`: a brew cask (identified via Caskroom) — upgrade/
/// uninstall must carry `--cask`, otherwise brew looks it up as a formula
/// (not found, or hits a same-named formula by mistake).
pub fn action_command(
    source: CliSource,
    package: &str,
    action: CliAction,
    cask: bool,
) -> Option<ActionCommand> {
    let pkg = package.trim();
    if pkg.is_empty() {
        return None;
    }
    if pkg.starts_with('-') {
        // Reject flag-injection shapes outright rather than inserting a
        // `--` separator: package names come from disk-path parsing
        // (Cellar/Caskroom/.pnpm segments), so a leading `-` can only be
        // a malicious construction; meanwhile package managers disagree
        // on `--` support (brew has its own parser, cargo subcommands
        // vary), and breaking legitimate names for defense is not worth
        // it. No legal package name (formula/crate/npm package) starts
        // with `-`, so rejecting has no side effects.
        return None;
    }
    if source == CliSource::Homebrew && cask {
        return match action {
            CliAction::Update => Some(ActionCommand {
                program: "brew".into(),
                args: vec!["upgrade".into(), "--cask".into(), pkg.into()],
            }),
            CliAction::Uninstall => Some(ActionCommand {
                program: "brew".into(),
                args: vec!["uninstall".into(), "--cask".into(), pkg.into()],
            }),
            // Delete is not a package-manager action (trash_command
            // channel); the matrix never produces one
            CliAction::Remove => None,
        };
    }
    match (source, action) {
        (CliSource::Homebrew, CliAction::Update) => Some(ActionCommand {
            program: "brew".into(),
            args: vec!["upgrade".into(), pkg.into()],
        }),
        (CliSource::Homebrew, CliAction::Uninstall) => Some(ActionCommand {
            program: "brew".into(),
            args: vec!["uninstall".into(), pkg.into()],
        }),
        (CliSource::Npm, CliAction::Update) => Some(ActionCommand {
            program: "npm".into(),
            args: vec!["install".into(), "-g".into(), format!("{pkg}@latest")],
        }),
        (CliSource::Npm, CliAction::Uninstall) => Some(ActionCommand {
            program: "npm".into(),
            args: vec!["uninstall".into(), "-g".into(), pkg.into()],
        }),
        (CliSource::Pnpm, CliAction::Update) => Some(ActionCommand {
            program: "pnpm".into(),
            args: vec!["add".into(), "-g".into(), format!("{pkg}@latest")],
        }),
        (CliSource::Pnpm, CliAction::Uninstall) => Some(ActionCommand {
            program: "pnpm".into(),
            args: vec!["remove".into(), "-g".into(), pkg.into()],
        }),
        (CliSource::Bun, CliAction::Update) => Some(ActionCommand {
            program: "bun".into(),
            args: vec!["add".into(), "-g".into(), format!("{pkg}@latest")],
        }),
        (CliSource::Bun, CliAction::Uninstall) => Some(ActionCommand {
            program: "bun".into(),
            args: vec!["remove".into(), "-g".into(), pkg.into()],
        }),
        (CliSource::Cargo, CliAction::Update) => Some(ActionCommand {
            program: "cargo".into(),
            // No --locked: an upgrade is precisely about updating
            // dependencies beyond the lockfile
            args: vec!["install".into(), pkg.into()],
        }),
        (CliSource::Cargo, CliAction::Uninstall) => Some(ActionCommand {
            program: "cargo".into(),
            args: vec!["uninstall".into(), pkg.into()],
        }),
        // npx cache update: @latest resolves the new version into a new
        // _npx hash directory (old directories are left for npm cache
        // clean; the scan reads the version from the latest directory,
        // i.e. "updated"). The trailing --version lets regular CLIs print
        // and exit; stdio-server types that don't know the flag also exit
        // immediately on stdin EOF (run_child_streaming always uses null)
        // — the cache is populated before anything runs, so the exit code
        // doesn't affect the update result
        (CliSource::Npx, CliAction::Update) => Some(ActionCommand {
            program: "npx".into(),
            args: vec!["-y".into(), format!("{pkg}@latest"), "--version".into()],
        }),
        _ => None,
    }
}

/// Eligibility for standalone-tool deletion: only Standalone/Unknown
/// sources with **no package manager to fall back on** (no package name —
/// named packages go through package-manager uninstall, already covered
/// by the action matrix). Other sources (brew/npm/pipx/go…) each have
/// their own owner and don't belong in the Trash.
pub fn removable_standalone(tool: &super::CliTool) -> bool {
    matches!(tool.source, CliSource::Standalone | CliSource::Unknown)
        && tool.package.as_deref().is_none_or(|p| p.trim().is_empty())
}

/// Delete-command construction (pure function): macOS **Trash** semantics
/// — `osascript` asks Finder to move the file into the Trash, where it can
/// be restored. osascript is a system binary (/usr/bin) with none of the
/// unknown-binary side effects of the jconsole kind; the command travels
/// via argv (no shell concatenation). Three path-shape rejections: empty /
/// relative (a `POSIX file` resolves against the cwd — undefined
/// behavior) / containing `"` (the AppleScript string-literal terminator —
/// planting `x" & (do shell script "evil") & "` in a path injects
/// arbitrary AppleScript; legal executable paths contain no quotes, so
/// rejecting has no side effects. Paths with `\` only make osascript fail
/// to compile — they cannot escape the string and are not an injection
/// surface).
pub fn trash_command(path: &str) -> Option<ActionCommand> {
    let p = path.trim();
    if p.is_empty() || !p.starts_with('/') || p.contains('"') {
        return None;
    }
    Some(ActionCommand {
        program: "osascript".into(),
        args: vec![
            "-e".into(),
            format!("tell application \"Finder\" to delete POSIX file \"{p}\""),
        ],
    })
}

/// Registry of in-flight actions (basis for the UI's local spinner and
/// disabled state; key = the tool's identity key)
#[derive(Default)]
pub struct ActiveActions {
    inner: StdMutex<HashMap<String, CliAction>>,
}

impl ActiveActions {
    pub fn contains(&self, key: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(key)
    }

    pub fn snapshot(&self) -> HashMap<String, CliAction> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// CAS-style registration: returns false when already executing
    /// (guards against double-clicks retriggering the same action)
    pub fn insert_if_absent(&self, key: &str, action: CliAction) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(key.into(), action).is_none()
    }

    pub fn remove(&self, key: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }
}

/// "Family" partitioning for the same-origin serial queues of CLI actions:
/// **"same origin" means the same global-directory family**, not a 1:1 map
/// of [`CliSource`] — the npm family (Npm/Pnpm/Bun/Npx) all operate on the
/// npm global ecosystem (global node_modules / _npx cache) and share one
/// queue; Homebrew's formulas and casks both live in Cellar/Caskroom and
/// share one queue; Cargo gets one. Motivation: the reify stage of
/// npm-family package managers first moves the old bin symlink away and
/// only builds the new link seconds later (the race window behind the
/// codex-disappearance incident) — two concurrent same-family actions keep
/// landing in each other's half-updated window; cross-family (e.g. npm vs.
/// brew) directories are unrelated, and serializing them is just wasted
/// waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionLane {
    /// The npm global ecosystem: Npm/Pnpm/Bun/Npx share one queue
    NpmFamily,
    /// Homebrew: Cellar/Caskroom (formulas and casks share the queue)
    Homebrew,
    /// Cargo: ~/.cargo
    Cargo,
}

impl ActionLane {
    /// Install source → owning queue; None = not queued (pipx/go/
    /// standalone/unknown — no shared directory family to compete over,
    /// serializing is just wasted waiting). Remove is nominally an action
    /// but goes through the Trash channel (osascript), unrelated to
    /// package-manager directories, and is never queued
    pub fn of(source: CliSource) -> Option<Self> {
        match source {
            CliSource::Npm | CliSource::Pnpm | CliSource::Bun | CliSource::Npx => {
                Some(Self::NpmFamily)
            }
            CliSource::Homebrew => Some(Self::Homebrew),
            CliSource::Cargo => Some(Self::Cargo),
            CliSource::Pipx | CliSource::Go | CliSource::Standalone | CliSource::Unknown => None,
        }
    }
}

/// A set of one permit=1 concurrency slot per lane (the runtime carrier
/// of [`ActionLane`]). The permit is held for the whole action-execution
/// lifecycle (spawn → process exit → log end broadcast complete) — the
/// engine's execution core only emits the begin log after acquiring, so
/// queued actions emit no fake start; waiters wake in arrival order (the
/// FIFO semantics of a tokio Semaphore), i.e. queuing. Cannot derive
/// Default: a Semaphore's default is 0 permits (fully blocked).
pub struct ActionLanes {
    npm_family: Semaphore,
    homebrew: Semaphore,
    cargo: Semaphore,
}

impl Default for ActionLanes {
    fn default() -> Self {
        Self {
            npm_family: Semaphore::new(1),
            homebrew: Semaphore::new(1),
            cargo: Semaphore::new(1),
        }
    }
}

impl ActionLanes {
    fn semaphore(&self, lane: ActionLane) -> &Semaphore {
        match lane {
            ActionLane::NpmFamily => &self.npm_family,
            ActionLane::Homebrew => &self.homebrew,
            ActionLane::Cargo => &self.cargo,
        }
    }

    /// Enqueue into the source's lane and take the only slot (same-family
    /// serialization); None = the source isn't queued, pass through. The
    /// returned permit lives until drop; if the future is cancelled while
    /// waiting, the queued reservation is released with it (cancel-safe,
    /// no ghost occupancy)
    pub(crate) async fn acquire(&self, source: CliSource) -> Option<SemaphorePermit<'_>> {
        let lane = ActionLane::of(source)?;
        let permit = self
            .semaphore(lane)
            .acquire()
            .await
            .expect("action-queue semaphore is never closed");
        Some(permit)
    }

    /// Tests only: non-blocking slot probe (taken when free; None when the
    /// queue is full or the source isn't queued)
    #[cfg(test)]
    fn try_acquire(&self, source: CliSource) -> Option<SemaphorePermit<'_>> {
        let lane = ActionLane::of(source)?;
        self.semaphore(lane).try_acquire().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_matrix_per_source() {
        let brew_up = action_command(CliSource::Homebrew, "gh", CliAction::Update, false).unwrap();
        assert_eq!(brew_up.program, "brew");
        assert_eq!(brew_up.args, vec!["upgrade", "gh"]);
        let npm_up = action_command(
            CliSource::Npm,
            "@scope/claude-code",
            CliAction::Update,
            false,
        )
        .unwrap();
        assert_eq!(
            npm_up.args,
            vec!["install", "-g", "@scope/claude-code@latest"]
        );
        let cargo_rm =
            action_command(CliSource::Cargo, "ripgrep", CliAction::Uninstall, false).unwrap();
        assert_eq!(cargo_rm.args, vec!["uninstall", "ripgrep"]);
        let brew_rm =
            action_command(CliSource::Homebrew, "ffmpeg", CliAction::Uninstall, false).unwrap();
        assert_eq!(brew_rm.args, vec!["uninstall", "ffmpeg"]);
    }

    #[test]
    fn unsupported_sources_return_none() {
        // Npx only enables update (cache refresh); uninstall gets no
        // command — see the function header comment
        for source in [
            CliSource::Pipx,
            CliSource::Go,
            CliSource::Standalone,
            CliSource::Unknown,
        ] {
            for action in [CliAction::Update, CliAction::Uninstall] {
                assert!(
                    action_command(source, "whatever", action, false).is_none(),
                    "{source:?} should not have a command"
                );
            }
        }
        assert!(action_command(CliSource::Npx, "w", CliAction::Uninstall, false).is_none());
        // Empty package names are rejected too
        assert!(action_command(CliSource::Homebrew, "  ", CliAction::Update, false).is_none());
    }

    /// Update command for an npx cache entry: @latest refreshes the cache
    /// and --version for a quick exit (stdio-server types rely on the null
    /// stdin fallback); uninstall never gets a command
    #[test]
    fn npx_update_refreshes_cache_only() {
        let c = action_command(
            CliSource::Npx,
            "chrome-devtools-mcp",
            CliAction::Update,
            false,
        )
        .unwrap();
        assert_eq!(c.program, "npx");
        assert_eq!(
            c.args,
            vec!["-y", "chrome-devtools-mcp@latest", "--version"]
        );
        assert!(action_command(CliSource::Npx, "x", CliAction::Uninstall, false).is_none());
        assert!(action_command(CliSource::Npx, "x", CliAction::Remove, false).is_none());
    }

    /// Remove is the Trash channel (trash_command), bypassing package
    /// managers: for any source/package combination, action_command must
    /// not build a command for it
    #[test]
    fn remove_never_builds_a_package_manager_command() {
        for source in [
            CliSource::Homebrew,
            CliSource::Npm,
            CliSource::Pnpm,
            CliSource::Bun,
            CliSource::Cargo,
            CliSource::Standalone,
        ] {
            assert!(
                action_command(source, "gh", CliAction::Remove, false).is_none(),
                "{source:?} remove should not have a package-manager command"
            );
        }
        assert!(action_command(CliSource::Homebrew, "flutter", CliAction::Remove, true).is_none());
    }

    /// Deletion eligibility matrix: only Standalone/Unknown without a
    /// package name are deletable; a package name (including the
    /// pending-report stub shape) and every other source are rejected —
    /// their uninstall belongs to a package manager / their own owner
    #[test]
    fn removable_standalone_matrix() {
        let base = |source: CliSource, package: Option<&str>| super::super::CliTool {
            key: "k".into(),
            name: "t".into(),
            path: "/bin/t".into(),
            source,
            package: package.map(str::to_string),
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
        };
        assert!(removable_standalone(&base(CliSource::Standalone, None)));
        assert!(removable_standalone(&base(CliSource::Unknown, None)));
        // A package manager to fall back on (package name present) →
        // rejected (package-semantics tools go through the uninstall
        // matrix)
        assert!(!removable_standalone(&base(
            CliSource::Standalone,
            Some("x")
        )));
        assert!(!removable_standalone(&base(CliSource::Unknown, Some("x"))));
        // Other sources each have their own owner, not the Trash
        for source in [
            CliSource::Homebrew,
            CliSource::Npm,
            CliSource::Pnpm,
            CliSource::Bun,
            CliSource::Cargo,
            CliSource::Pipx,
            CliSource::Go,
            CliSource::Npx,
        ] {
            assert!(
                !removable_standalone(&base(source, None)),
                "{source:?} is not deletable"
            );
        }
    }

    /// Trash-command construction: a legal absolute path yields an
    /// osascript Finder delete; three shape rejections (empty / relative /
    /// containing quotes — quotes are the AppleScript injection surface,
    /// see the trash_command doc)
    #[test]
    fn trash_command_builds_osascript_and_rejects_bad_shapes() {
        let cmd = trash_command("/Users/x/.local/bin/dws").unwrap();
        assert_eq!(cmd.program, "osascript");
        assert_eq!(
            cmd.args,
            vec![
                "-e".to_string(),
                "tell application \"Finder\" to delete POSIX file \"/Users/x/.local/bin/dws\""
                    .to_string(),
            ]
        );
        // Paths with spaces go into the AppleScript string verbatim
        // (argv delivery, no shell concatenation)
        assert!(trash_command("/opt/my tools/bin").is_some());
        assert!(trash_command("").is_none(), "empty path rejected");
        assert!(trash_command("   ").is_none(), "whitespace path rejected");
        assert!(
            trash_command("relative/path").is_none(),
            "relative path rejected"
        );
        assert!(
            trash_command("/bin/x\" & (do shell script \"evil\") & \"").is_none(),
            "quote-injection shape rejected"
        );
    }

    /// cask and formula share the Homebrew source, so the command matrix
    /// must route them separately (a missing --cask looks up / uninstalls
    /// by formula name by mistake)
    #[test]
    fn cask_commands_carry_the_flag() {
        let up = action_command(CliSource::Homebrew, "flutter", CliAction::Update, true).unwrap();
        assert_eq!(up.args, vec!["upgrade", "--cask", "flutter"]);
        let rm =
            action_command(CliSource::Homebrew, "flutter", CliAction::Uninstall, true).unwrap();
        assert_eq!(rm.args, vec!["uninstall", "--cask", "flutter"]);
    }

    /// The three npm-family channels (npm/pnpm/bun) each get correct
    /// commands — attribution accuracy directly decides which package
    /// manager the upgrade lands on (npm -g can't install into pnpm's
    /// directory and would leave a duplicate old version)
    #[test]
    fn npm_family_commands_route_to_their_manager() {
        let pnpm_up =
            action_command(CliSource::Pnpm, "prettier", CliAction::Update, false).unwrap();
        assert_eq!(pnpm_up.program, "pnpm");
        assert_eq!(pnpm_up.args, vec!["add", "-g", "prettier@latest"]);
        let bun_up = action_command(CliSource::Bun, "prettier", CliAction::Update, false).unwrap();
        assert_eq!(bun_up.program, "bun");
        assert_eq!(bun_up.args, vec!["add", "-g", "prettier@latest"]);
        let pnpm_rm =
            action_command(CliSource::Pnpm, "prettier", CliAction::Uninstall, false).unwrap();
        assert_eq!(pnpm_rm.args, vec!["remove", "-g", "prettier"]);
        let bun_rm =
            action_command(CliSource::Bun, "prettier", CliAction::Uninstall, false).unwrap();
        assert_eq!(bun_rm.args, vec!["remove", "-g", "prettier"]);
    }

    /// Flag-injection shapes: package names starting with `-` (malformed
    /// segments parsed from disk paths) are rejected outright with no
    /// command built — no legal package name starts with `-`
    #[test]
    fn leading_dash_package_is_rejected() {
        for source in [
            CliSource::Homebrew,
            CliSource::Npm,
            CliSource::Pnpm,
            CliSource::Bun,
            CliSource::Cargo,
        ] {
            for action in [CliAction::Update, CliAction::Uninstall] {
                assert!(
                    action_command(source, "-evil", action, false).is_none(),
                    "{source:?} should not accept a leading-dash package name"
                );
            }
        }
        // The cask branch guards this too
        assert!(action_command(CliSource::Homebrew, "-evil", CliAction::Uninstall, true).is_none());
    }

    #[test]
    fn active_actions_tracks_keys() {
        let a = ActiveActions::default();
        assert!(a.insert_if_absent("k", CliAction::Update));
        assert!(
            !a.insert_if_absent("k", CliAction::Update),
            "duplicate registration rejected"
        );
        assert!(a.contains("k"));
        assert_eq!(a.snapshot().len(), 1);
        a.remove("k");
        assert!(
            a.insert_if_absent("k", CliAction::Update),
            "re-registrable after removal"
        );
    }

    /// Same-origin queue family partitioning: the four npm-family sources
    /// (Npm/Pnpm/Bun/Npx) share one queue for the npm global ecosystem;
    /// Homebrew (formulas/casks together) and Cargo get one each; the
    /// remaining sources (pipx/go/standalone/unknown) are not queued
    #[test]
    fn lane_mapping_groups_npm_family_and_splits_ecosystems() {
        let npm = ActionLane::of(CliSource::Npm).expect("npm has a lane");
        for s in [CliSource::Pnpm, CliSource::Bun, CliSource::Npx] {
            assert_eq!(
                ActionLane::of(s),
                Some(npm),
                "{s:?} shares the npm family lane"
            );
        }
        let brew = ActionLane::of(CliSource::Homebrew).expect("brew has a lane");
        assert_ne!(Some(brew), Some(npm), "brew does not share a lane with npm");
        let cargo = ActionLane::of(CliSource::Cargo).expect("cargo has a lane");
        assert_ne!(
            Some(cargo),
            Some(npm),
            "cargo does not share a lane with npm"
        );
        assert_ne!(
            Some(cargo),
            Some(brew),
            "cargo does not share a lane with brew"
        );
        for s in [
            CliSource::Pipx,
            CliSource::Go,
            CliSource::Standalone,
            CliSource::Unknown,
        ] {
            assert_eq!(ActionLane::of(s), None, "{s:?} is not queued");
        }
    }

    /// Queue slot semantics: exactly one permit per lane (a second
    /// same-family acquire is rejected), cross-family acquires don't block
    /// each other, and the same family can re-acquire after release
    #[tokio::test]
    async fn action_lanes_one_permit_per_lane_independent_across() {
        let lanes = ActionLanes::default();
        let npm_permit = lanes
            .try_acquire(CliSource::Npm)
            .expect("free lane can acquire");
        assert!(
            lanes.try_acquire(CliSource::Pnpm).is_none(),
            "second same-family (pnpm) permit rejected"
        );
        assert!(
            lanes.try_acquire(CliSource::Npx).is_none(),
            "second same-family (npx) permit rejected"
        );
        assert!(
            lanes.try_acquire(CliSource::Homebrew).is_some(),
            "cross-family (brew) not blocked"
        );
        drop(npm_permit);
        assert!(
            lanes.try_acquire(CliSource::Bun).is_some(),
            "same family can re-acquire after release"
        );
    }
}
