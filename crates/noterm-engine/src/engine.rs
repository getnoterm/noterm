//! Engine registry: project collection + lifecycle operations +
//! persistence + event/log broadcasting

use std::collections::{HashMap, VecDeque};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use crate::error::{EngineError, EngineResult};
use crate::logfile::LogPersistor;
use crate::metrics::{
    Actor, AuditEvent, EVENTS_RING_CAP, LiveDetail, METRICS_RING_CAP, MetricsSample,
    PROBE_RING_CAP, ProbeRecord, ProcRow, sample_tree,
};
use crate::service::{
    DEFAULT_RESTART_DELAY_MS, DEFAULT_STOP_GRACE_MS, Managed, start_service, stop_service,
};
use crate::types::{
    ConfigEvent, FailReason, LogEvent, PersistedStore, ProjectConfig, ServiceEvent,
    ServiceSnapshot, ServiceStatus, new_id,
};

/// The NoTerm engine: the single source of truth (within this instance)
/// for "is the service alive", shared by humans and Agents.
///
/// No Tauri dependency; the GUI shell and the future `noterm-mcp` get
/// consistent state through the same engine instance.
pub struct Engine {
    services: StdMutex<HashMap<String, Arc<Managed>>>,
    order: StdMutex<Vec<String>>,
    events_tx: broadcast::Sender<ServiceEvent>,
    config_events_tx: broadcast::Sender<ConfigEvent>,
    logs_tx: broadcast::Sender<LogEvent>,
    /// Project-set structure changes (add/remove/config edit; excluding
    /// run state) — for consumers like tray-menu rebuilds
    projects_changed_tx: broadcast::Sender<()>,
    /// The CLI tool manifest domain (a parallel domain: its own types/
    /// persistence/events, sharing no structure with the project domain)
    pub(crate) cli: crate::cli::CliState,
    /// Persistence mutex: different projects' start/stop hold their own
    /// op locks and can reach persist concurrently; interleaved tmp
    /// writes + rename could commit a truncated half-archive (next
    /// launch falls back to .bak = all config lost)
    persist_lock: StdMutex<()>,
    /// Monotonic log line sequence (shared across projects, injected
    /// into every Managed): line order is globally unique and never
    /// wraps even when a project is deleted and recreated (the
    /// frontend's seq dedup relies on this)
    log_seq: Arc<AtomicU64>,
    persist_path: Option<PathBuf>,
    /// Per-project log persistence directory (logs/<id>.log); None
    /// means logs stay in the memory ring only
    logs_dir: Option<PathBuf>,
    stop_grace_ms: AtomicU64,
    restart_delay_ms: AtomicU64,
    /// Adoption hints: a snapshot of running processes' pgids (persisted
    /// with the store; used to claim surviving processes after restart)
    runtime_hints: StdMutex<HashMap<String, crate::types::RuntimeHint>>,
    /// sysinfo sampler: held across calls so CPU% has a comparable
    /// previous frame
    sys: StdMutex<sysinfo::System>,
    // ---------- Live health (detail page right panel) data: rings are
    // all filled by background watcher tasks ----------
    /// Per-project resource sample ring (one frame per 3s, roughly the
    /// last 5 minutes); running projects only
    metrics: StdMutex<HashMap<String, VecDeque<MetricsSample>>>,
    /// Per-project process-tree rows from the latest sample (valid only
    /// while running; cleared on stop)
    proc_rows: StdMutex<HashMap<String, Vec<ProcRow>>>,
    /// Per-project access probe ring (roughly every 10s)
    probes: StdMutex<HashMap<String, VecDeque<ProbeRecord>>>,
    /// Activity-event ring (global; backfilled from the event file at
    /// startup, memory-authoritative afterwards, appended to disk)
    events: StdMutex<VecDeque<AuditEvent>>,
    /// Activity-event persistence (events.jsonl next to persist_path;
    /// memory-only when None)
    events_log: Option<crate::metrics::EventLog>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Engine {
    /// When `persist_path` is given, adding/removing/editing projects
    /// writes to disk automatically
    pub fn new(persist_path: Option<PathBuf>) -> Self {
        Self {
            services: StdMutex::new(HashMap::new()),
            order: StdMutex::new(Vec::new()),
            events_tx: broadcast::channel(256).0,
            config_events_tx: broadcast::channel(64).0,
            logs_tx: broadcast::channel(4096).0,
            projects_changed_tx: broadcast::channel(64).0,
            cli: crate::cli::CliState::new(None, None),
            persist_lock: StdMutex::new(()),
            log_seq: Arc::new(AtomicU64::new(0)),
            persist_path,
            logs_dir: None,
            stop_grace_ms: AtomicU64::new(DEFAULT_STOP_GRACE_MS),
            restart_delay_ms: AtomicU64::new(DEFAULT_RESTART_DELAY_MS),
            runtime_hints: StdMutex::new(HashMap::new()),
            sys: StdMutex::new(sysinfo::System::new()),
            metrics: StdMutex::new(HashMap::new()),
            proc_rows: StdMutex::new(HashMap::new()),
            probes: StdMutex::new(HashMap::new()),
            events: StdMutex::new(VecDeque::new()),
            events_log: None,
        }
    }

    /// Tests only: override the graceful-stop grace to shorten cases
    pub fn set_stop_grace(&self, d: Duration) {
        self.stop_grace_ms
            .store(d.as_millis() as u64, Ordering::SeqCst);
    }

    /// Tests only: shorten the auto-restart backoff (affects existing
    /// and future projects alike)
    pub fn set_restart_delay(&self, ms: u64) {
        self.restart_delay_ms.store(ms, Ordering::SeqCst);
        let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
        for m in map.values() {
            m.restart_delay_ms.store(ms, Ordering::SeqCst);
        }
    }

    /// Unified Managed construction entry: injects the current
    /// restart-backoff delay, log sequence and log persistor into the
    /// new project
    fn new_managed(&self, config: ProjectConfig) -> Arc<Managed> {
        let logs = self
            .logs_dir
            .as_ref()
            .map(|dir| Arc::new(LogPersistor::new(dir, &config.id)));
        let m = Arc::new(Managed::new(
            config,
            self.config_events_tx.clone(),
            Arc::clone(&self.log_seq),
            logs,
        ));
        m.restart_delay_ms.store(
            self.restart_delay_ms.load(Ordering::SeqCst),
            Ordering::SeqCst,
        );
        m
    }

    /// Restore the project list from the persisted file (returns an
    /// empty engine when the file doesn't exist).
    /// stacks is derived data: re-detected from the current directory
    /// at load — old archives without the field still get it filled,
    /// and manifest changes while the app was closed self-heal the same
    /// way.
    /// Right after loading, surviving processes are claimed: process
    /// groups launched by the previous run and still alive after exit
    /// are adopted in the Running state.
    pub fn load(persist_path: PathBuf) -> Self {
        Self::load_inner(persist_path, None)
    }

    /// Same as [`Engine::load`], but mounts the per-project log
    /// persistence directory: after loading, each project's history is
    /// backfilled from `logs/<id>.log` into the memory ring (the
    /// frontend pulls it via tail_logs for display).
    pub fn load_with_logs(persist_path: PathBuf, logs_dir: PathBuf) -> Self {
        Self::load_inner(persist_path, Some(logs_dir))
    }

    fn load_inner(persist_path: PathBuf, logs_dir: Option<PathBuf>) -> Self {
        let mut engine = Self::new(Some(persist_path.clone()));
        engine.logs_dir = logs_dir;
        if let Some(dir) = &engine.logs_dir
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            // If the directory can't be created, degrade to memory-only
            // logs; don't block startup
            eprintln!("log dir creation failed (falling back to in-memory logs): {e}");
            engine.logs_dir = None;
        }
        // Mount activity-event persistence + history backfill
        // (events.jsonl next to the archive)
        engine.events_log = Some(crate::metrics::EventLog::new(
            persist_path.with_file_name("events.jsonl"),
        ));
        // The CLI domain's two persistence layers (same directory as the
        // project archive; cache rebuildable, user never)
        engine.cli = crate::cli::CliState::new(
            Some(persist_path.with_file_name("cli-cache.json")),
            Some(persist_path.with_file_name("cli-user.json")),
        );
        {
            let mut ring = engine.events.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(log) = &engine.events_log {
                log.load_into(&mut ring, EVENTS_RING_CAP);
            }
        }
        let Ok(json) = std::fs::read_to_string(&persist_path) else {
            return engine;
        };
        let store = match serde_json::from_str::<PersistedStore>(&json) {
            Ok(store) => store,
            Err(_) => {
                // A corrupt archive is renamed aside before returning an
                // empty engine: treating it as empty outright would let
                // the first persist silently overwrite the original
                // file, losing all project config to a single transient
                // bad read
                let bak = persist_path.with_extension("json.bak");
                let _ = std::fs::rename(&persist_path, &bak);
                return engine;
            }
        };
        {
            let mut map = engine.services.lock().unwrap_or_else(|e| e.into_inner());
            let mut order = engine.order.lock().unwrap_or_else(|e| e.into_inner());
            for mut config in store.projects {
                let id = config.id.clone();
                if map.contains_key(&id) {
                    continue;
                }
                config.stacks = crate::stacks::detect_stacks(std::path::Path::new(&config.path));
                map.insert(id.clone(), engine.new_managed(config));
                order.push(id);
            }
        }
        // History log backfill: files → memory rings (the frontend pulls
        // recent lines via tail_logs after startup); each line takes its
        // sequence number from the shared counter, staying monotonic
        // with the live lines that follow (the frontend's seq dedup
        // relies on this)
        {
            let map = engine.services.lock().unwrap_or_else(|e| e.into_inner());
            for m in map.values() {
                if let Some(p) = &m.logs {
                    p.load_into(&m.ring, &m.log_seq);
                }
            }
        }
        *engine
            .runtime_hints
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store.runtime;
        engine.adopt_survivors();
        engine
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<ServiceEvent> {
        self.events_tx.subscribe()
    }

    /// Config-change subscription (currently emitted only when an
    /// access entry is auto-detected)
    pub fn subscribe_config_events(&self) -> broadcast::Receiver<ConfigEvent> {
        self.config_events_tx.subscribe()
    }

    /// Project-set structure-change subscription (emitted on add/remove/
    /// config edit, empty payload — consumers pull the full state
    /// themselves)
    pub fn subscribe_projects_changed(&self) -> broadcast::Receiver<()> {
        self.projects_changed_tx.subscribe()
    }

    pub fn subscribe_logs(&self) -> broadcast::Receiver<LogEvent> {
        self.logs_tx.subscribe()
    }

    // ---------- CLI tool manifest domain (parallel-domain delegation;
    // semantics in the cli module docs) ----------

    /// Live subscription to action output (the shell layer forwards it
    /// as the cli-action-log global event)
    pub fn subscribe_cli_logs(
        &self,
    ) -> tokio::sync::broadcast::Receiver<crate::cli::CliActionLogEvent> {
        self.cli.subscribe_logs()
    }

    /// Output archive of a tool's most recent action (fills the tail
    /// when the detail page cold-opens)
    pub fn cli_action_log(&self, key: &str) -> Option<crate::cli::CliActionLog> {
        self.cli.action_log(key)
    }

    pub fn cli_snapshot(&self) -> crate::cli::CliSnapshot {
        self.cli.snapshot()
    }

    /// Whether a scan is in progress (UI scan state / endpoint
    /// re-entry guard)
    pub fn cli_scanning(&self) -> bool {
        self.cli.scanning()
    }

    pub fn subscribe_cli_events(&self) -> broadcast::Receiver<crate::cli::CliEvent> {
        self.cli.subscribe()
    }

    /// The "tell" entry after the server queries the registry's latest
    /// (network only at the edge)
    pub fn set_cli_latest(&self, latest: HashMap<String, Option<String>>) {
        self.cli.set_latest(latest);
    }

    /// The "tell" entry after the server queries registry **metadata**
    /// (version + description/license) (semantics in
    /// `CliState::set_meta`; the engine itself sends no network
    /// requests)
    pub fn set_cli_meta(&self, meta: HashMap<String, crate::cli::CliRegistryMeta>) {
        self.cli.set_meta(meta);
    }

    pub fn report_cli_install(
        &self,
        name: &str,
        package: Option<&str>,
        version: Option<&str>,
        agent: &str,
    ) -> crate::cli::Attribution {
        self.cli.report_install(name, package, version, agent)
    }

    /// Manual-layer write (GUI only; no HTTP/MCP entry)
    pub fn cli_set_user(&self, key: &str, patch: crate::cli::CliUserPatch) -> bool {
        self.cli.set_user(key, patch)
    }

    /// Integration tests only: plant a tool entry directly (server-side
    /// tests need queryable tools with package semantics, a shape the
    /// scan/report paths can't reach). Never call from production code.
    #[doc(hidden)]
    pub fn seed_cli_tool(&self, tool: crate::cli::CliTool) {
        self.seed_cli_tools([tool]);
    }

    /// Batch version of [`Engine::seed_cli_tool`]: one apply_scan lands
    /// them all. Seeding them one by one would clear each other —
    /// apply_scan's semantics are "unscanned this round means removed"
    /// (anti-uninstall-residue), so multi-tool test scenarios must land
    /// in one shot (hit during integration testing).
    #[doc(hidden)]
    pub fn seed_cli_tools(&self, tools: impl IntoIterator<Item = crate::cli::CliTool>) {
        let fresh: HashMap<String, crate::cli::CliTool> =
            tools.into_iter().map(|t| (t.key.clone(), t)).collect();
        self.cli.apply_scan(fresh);
    }

    /// Demo ISO 8601 timestamps (n days back from now, at UTC midnight —
    /// a realistic shape suffices; no chrono dependency, days→Gregorian
    /// date is hand-written via the civil_from_days algorithm)
    fn iso_days_ago(now_ms: u64, days: u64) -> String {
        let days_since_epoch = ((now_ms / 1000).saturating_sub(days * 86_400)) / 86_400;
        let z = days_since_epoch as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        format!("{y:04}-{m:02}-{d:02}T00:00:00.000Z")
    }

    /// NOTERM_SEED_DEMO acceptance helper: inject demo CLI tools
    /// (demo:-prefixed keys, surviving scans). Covers all
    /// source/status/multi-bin-package/attribution shapes plus the
    /// Agents-domain demo shapes (list hits — including scoped-package
    /// and bare-bin shapes, the reverse index, and standalone-install
    /// file size/signature), for UI acceptance and action integration —
    /// without touching real scan results or writing the manual layer.
    /// Idempotent: repeated calls create no duplicate entries.
    pub fn seed_cli_demo(&self) {
        use crate::cli::{AgentConfidence, Attribution, AttributionKind, CliSource, CliTool};
        let now = crate::types::now_ms();
        let day = 24 * 3600 * 1000u64;
        let mk = |key: &str,
                  name: &str,
                  path: &str,
                  source: CliSource,
                  package: Option<&str>,
                  bins: Option<Vec<String>>,
                  version: Option<&str>,
                  latest: Option<&str>,
                  installed_days_ago: u64,
                  attribution: Attribution| {
            CliTool {
                key: format!("demo:{key}"),
                name: name.into(),
                path: path.into(),
                source,
                package: package.map(str::to_string),
                bins,
                version: version.map(str::to_string),
                latest: latest.map(str::to_string),
                checked_at_ms: None,
                repository: None,
                install_cmd: None,
                cask: false,
                installed_at_ms: Some(now - installed_days_ago * day),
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
                attribution,
            }
        };
        let agent = |name: &str, days: u64| Attribution {
            kind: AttributionKind::Agent,
            agent: Some(name.into()),
            evidence: None,
            at_ms: Some(now - days * day),
        };
        let mut tools = vec![
            // Update available (accent) + Agent attribution
            mk(
                "brew:gh:gh",
                "gh",
                "/opt/homebrew/bin/gh",
                CliSource::Homebrew,
                Some("gh"),
                None,
                Some("2.97.0"),
                Some("2.98.0"),
                40,
                agent("Claude Code", 40),
            ),
            // Up to date + manual attribution
            mk(
                "npm:@anthropic-ai/claude-code:claude",
                "claude",
                "/opt/homebrew/bin/claude",
                CliSource::Npm,
                Some("@anthropic-ai/claude-code"),
                Some(vec!["claude-agent".into(), "claude-kit".into()]),
                Some("2.1.263"),
                Some("2.1.263"),
                10,
                Attribution {
                    kind: AttributionKind::Manual,
                    ..Default::default()
                },
            ),
            // Multi-bin package (the brew ffmpeg family aggregated into
            // one entry) + not checked
            mk(
                "brew:ffmpeg:ffmpeg",
                "ffmpeg",
                "/opt/homebrew/bin/ffmpeg",
                CliSource::Homebrew,
                Some("ffmpeg"),
                Some(vec!["ffprobe".into(), "ffplay".into(), "ffserver".into()]),
                Some("8.1.1"),
                None,
                200,
                Attribution::unknown(),
            ),
            // cargo + inferred attribution
            mk(
                "cargo:ripgrep:rg",
                "rg",
                "/Users/demo/.cargo/bin/rg",
                CliSource::Cargo,
                Some("ripgrep"),
                Some(vec!["ripgrep-all".into()]),
                Some("14.1.1"),
                None,
                300,
                Attribution {
                    kind: AttributionKind::Inferred,
                    evidence: Some("brew install ripgrep · timing matches".into()),
                    ..Default::default()
                },
            ),
            // Standalone binary + version unknown (file size/signature/
            // Agent attribution filled in below)
            mk(
                "bin:dws:/Users/demo/.local/bin",
                "dws",
                "/Users/demo/.local/bin/dws",
                CliSource::Standalone,
                None,
                None,
                None,
                None,
                150,
                Attribution::unknown(),
            ),
        ];
        // Demo Agent (list-hit shape): codex — @openai/codex is a
        // built-in list member
        let mut codex = mk(
            "npm:@openai/codex:codex",
            "codex",
            "/opt/homebrew/bin/codex",
            CliSource::Npm,
            Some("@openai/codex"),
            None,
            Some("0.50.0"),
            Some("0.50.0"),
            20,
            Attribution::unknown(),
        );
        codex.agent_confidence = Some(AgentConfidence::Known);
        // Agent metadata demo: login state + MCP mount list (including
        // the noterm bootstrap shape — the data source of the
        // "integrated with NoTerm" badge; exa/playwright are common
        // third-party MCP server shapes)
        codex.login_state = Some(true);
        codex.mcp_servers = Some(vec!["noterm".into(), "exa".into(), "playwright".into()]);
        tools.push(codex);
        // Demo Agent (an extended list shape): kimi — scoped-package
        // hit (Kimi Code, @moonshot-ai/kimi-code)
        let mut kimi = mk(
            "npm:@moonshot-ai/kimi-code:kimi",
            "kimi",
            "/opt/homebrew/bin/kimi",
            CliSource::Npm,
            Some("@moonshot-ai/kimi-code"),
            None,
            Some("1.0.6"),
            None,
            3,
            Attribution::unknown(),
        );
        kimi.agent_confidence = Some(AgentConfidence::Known);
        tools.push(kimi);
        // Demo Agent (an extended list shape): dsh — DeepSeek Harness's
        // bare-bin hit (source install without a package name; a
        // separate entry from the tool-domain demo's dws)
        let mut dsh = mk(
            "bin:dsh:/Users/demo/.local/bin",
            "dsh",
            "/Users/demo/.local/bin/dsh",
            CliSource::Standalone,
            None,
            None,
            None,
            None,
            7,
            Attribution::unknown(),
        );
        dsh.agent_confidence = Some(AgentConfidence::Known);
        tools.push(dsh);
        // Agents-domain enhancement of existing entries: claude is also
        // a list member (Known); gh gets a registry
        // description/license and version history (detail-row and
        // timeline demos; brew sources have no per-version times on the
        // real path — demo data is for visual acceptance only); dws
        // switches to Agent attribution (the reverse-index row of the
        // codex detail) + standalone-install file size and an unsigned
        // verdict (warning-dot demo). used_by isn't demoed (the
        // demo-http project lives in /tmp with no dependency evidence
        // to index; the real Tools×Projects two-way mounting is covered
        // by tests and real machines)
        for t in &mut tools {
            match t.name.as_str() {
                "claude" => t.agent_confidence = Some(AgentConfidence::Known),
                "gh" => {
                    t.description = Some("GitHub's official command line tool".into());
                    t.license = Some("MIT".into());
                    t.version_history = Some(
                        [
                            ("2.98.0", 2),
                            ("2.97.0", 16),
                            ("2.96.0", 30),
                            ("2.95.0", 44),
                        ]
                        .into_iter()
                        .map(|(v, days_ago)| crate::cli::VersionPoint {
                            version: v.into(),
                            iso_time: Self::iso_days_ago(now, days_ago),
                        })
                        .collect(),
                    );
                }
                "dws" => {
                    t.attribution = agent("Codex", 150);
                    t.file_size = Some(18_874_368);
                    t.code_signed = Some(false);
                }
                _ => {}
            }
        }
        self.cli
            .apply_scan(tools.into_iter().map(|t| (t.key.clone(), t)).collect());
    }

    /// Startup purge when NOTERM_SEED_DEMO is unset: clear the fake
    /// `demo:`-prefixed entries baked into the archive by past
    /// acceptance sessions — demo entries exist only in sessions
    /// carrying the env (surviving scans after seeding); sessions
    /// without the env (including release builds) must not let fake
    /// data mingle with the real manifest. Called by the shell setup
    /// before the first scan. Returns whether entries were removed.
    pub fn purge_cli_demo(&self) -> bool {
        self.cli.purge_demo_entries()
    }

    /// Scan the CLI manifest in the background (re-entry guarded).
    /// Driven by shell setup and the server scan endpoint — never on
    /// the startup critical path, since shellenv's real-PATH capture
    /// itself spawns a subprocess.
    pub async fn run_cli_scan(self: Arc<Self>) {
        loop {
            // CAS re-entry guard: check-then-set would let both through
            // under concurrent triggers (HTTP scan endpoint + shell
            // command + post-action rescans). Turned-away requests must
            // not be silently dropped (the codex incident: a post-action
            // rescan hitting an in-flight scan was swallowed, and the
            // entry lost in npm's half-updated window never healed) —
            // register the redrive flag; the current holder runs one
            // more round after wrapping up, guaranteeing the last
            // requester's scan always lands
            if !self.cli.start_scanning() {
                self.cli.request_scan_redrive();
                // Race-window recheck: there is no common lock between
                // registering and the holder's wrap-up, so the
                // interleaving t1(CAS fail) < t2(holder
                // set_scanning(false)) < t4(holder takes false, exits) <
                // t3(this task sets the flag) exists — the flag lands
                // where nobody reads it anymore and the request is lost
                // anyway. After setting, re-read scanning: already
                // false means the holder finished exactly in the gap, so
                // this task takes over the redrive itself (continue
                // re-runs the CAS). No livelock: on a passing recheck it
                // re-acquires the CAS — if a competitor wins, this task
                // steps aside (the competitor's wrap-up will take the
                // just-set flag and run another round); if nobody wins,
                // this task takes over the scan; both paths converge,
                // at worst one extra round, never spinning.
                if !self.cli.scanning() {
                    continue;
                }
                return;
            }
            let path = crate::shellenv::shell_path().await;
            // Identity keys with an existing signature verdict and an
            // unchanged file size skip re-probing (aligned with the
            // version-keep semantics — codesign is a subprocess;
            // rerunning in full every round is pure waste when
            // standalone tools are many); a size change invalidates the
            // skip: once a standalone tool self-upgrades and swaps the
            // binary, the old verdict no longer matches the new file
            // and must be re-probed. Old entries without a size
            // (pre-upgrade cache) can't prove immutability → one
            // re-probe puts the size into the snapshot, and later
            // rounds restore the fast path
            let signed_known: std::collections::HashMap<String, u64> = {
                let tools = self.cli.tools_snapshot();
                tools
                    .values()
                    .filter_map(|t| {
                        t.code_signed
                            .and(t.file_size)
                            .map(|size| (t.key.clone(), size))
                    })
                    .collect()
            };
            let mut fresh = crate::cli::scan::full_scan(&path, &signed_known).await;
            // Agent metadata (login state + MCP mounts) is enriched at
            // the pipeline tail: runs only for entries identified as
            // Agents (saves IO), pure fs reads (agent_meta.rs, zero
            // subprocesses, zero network)
            crate::cli::agent_meta::enrich(&mut fresh).await;
            // Roster-agent missing detection: adapter kinds whose
            // home-directory config evidence is present but which
            // scanned zero entries this round — apply_scan uses this to
            // keep last round's old entries and flag cli_missing
            // (visible as missing; self-heals when the binary returns).
            // The verdict reads the previous round's cache snapshot
            // (it must happen before apply_scan consumes fresh); pure
            // fs existence reads (at most 6 stats), not worth
            // spawn_blocking
            let missing_agents = {
                let prev = self.cli.tools_snapshot();
                let home = std::env::var("HOME").unwrap_or_default();
                crate::cli::agent_meta::detect_missing(&prev, &fresh, std::path::Path::new(&home))
            };
            // Tools×Projects dependency index (dep_index.rs): the
            // project directories' node_modules/.bin symlinks +
            // Cargo.toml declarations → a package-name index. used_by is
            // mounted onto fresh and enters the table wholesale with
            // apply_scan (overwritten each round); the project-side
            // ProjectLocalTools lives in CliState and goes out with the
            // snapshot. Recalculation after project add/remove/edit
            // waits for the next scan (no real-time in MVP); fs reads
            // packed into spawn_blocking per scan discipline
            let projects = self.project_refs();
            let scan_projects = projects.clone();
            let index =
                tokio::task::spawn_blocking(move || crate::cli::dep_index::build(&scan_projects))
                    .await
                    .unwrap_or_default();
            crate::cli::dep_index::mount_used_by(&mut fresh, &index);
            let local = crate::cli::dep_index::project_tools(&fresh, &projects, &index);
            self.cli.set_project_tools(local);
            self.cli.apply_scan_missing(fresh, &missing_agents);
            self.cli.set_scanning(false);
            // Wrap-up takes the redrive: requests turned away during the
            // scan are honored here (exit when there were none)
            if !self.cli.take_scan_redrive() {
                return;
            }
        }
    }

    /// Project-side source of the Tools×Projects dependency index
    /// (registration order: (id, name, root)). Reads only three config
    /// fields, never touches run state
    fn project_refs(&self) -> Vec<(String, String, String)> {
        let services = self.services.lock().unwrap_or_else(|e| e.into_inner());
        let order = self.order.lock().unwrap_or_else(|e| e.into_inner());
        order
            .iter()
            .filter_map(|id| {
                services.get(id).map(|m| {
                    let config = m.config.lock().unwrap_or_else(|e| e.into_inner());
                    (id.clone(), config.name.clone(), config.path.clone())
                })
            })
            .collect()
    }

    /// In-flight CLI actions (key → action); basis for the UI's local
    /// spinner
    pub fn cli_active_actions(
        &self,
    ) -> std::collections::HashMap<String, crate::cli::action::CliAction> {
        self.cli.active_actions.snapshot()
    }

    /// Execute a CLI tool action (update/uninstall/standalone removal)
    /// — **GUI entry only** (no HTTP/MCP endpoint; the product design
    /// §8 permission red line). Commands are built by source
    /// (action::action_command) with the user's real PATH injected
    /// (same chain as launch_session); same-family actions queue
    /// serially via [`Self::run_queued_cli_action`] (one queue each for
    /// the npm family/brew/cargo, guarding against cross-competition
    /// over half-updated directories); a successful run triggers a
    /// rescan so the new version is immediately visible. Remove goes
    /// through the Trash channel ([`Self::run_cli_remove`], not
    /// queued). Returns Err(human-readable reason) for the frontend
    /// toast.
    pub async fn run_cli_action(
        self: Arc<Self>,
        key: &str,
        action: crate::cli::action::CliAction,
    ) -> Result<(), CliRunError> {
        let tool = {
            let tools = self.cli.tools_snapshot();
            tools
                .get(key)
                .cloned()
                .ok_or_else(|| CliRunError::bare("tool_not_found"))?
        };
        if action == crate::cli::action::CliAction::Remove {
            return self.run_cli_remove(key, &tool).await;
        }
        // The action surface of missing-state entries: the CLI is gone
        // from this machine (home-directory config remains, the entry
        // kept as missing) — nothing installed means nothing to
        // update/uninstall; reject in plain language without entering
        // the machinery (no action registered, no subprocess spawned).
        // The frontend hiding the action buttons is the main path; this
        // is the fallback defense.
        if tool.cli_missing {
            let code = if action == crate::cli::action::CliAction::Uninstall {
                "missing_tool_uninstall"
            } else {
                "missing_tool_update"
            };
            return Err(CliRunError::with_detail(code, tool.name.clone()));
        }
        let pkg = tool
            .package
            .as_deref()
            .ok_or_else(|| CliRunError::bare("no_package_semantics"))?;
        let cmd = crate::cli::action::action_command(tool.source, pkg, action, tool.cask)
            .ok_or_else(|| {
                CliRunError::with_detail("source_action_unsupported", tool.source.tag().to_string())
            })?;

        // Per-key re-entry guarding stays at request time
        // (insert_if_absent): queue waiting happens inside the lane, not
        // at the entrance — relaxing this would allow double-click
        // re-entry
        if !self.cli.active_actions.insert_if_absent(key, action) {
            return Err(CliRunError::bare("action_in_progress"));
        }
        self.cli.bump_event();

        // Wall-clock cap per kind. Updates run package-manager upgrades
        // whose wall time is dominated by downloads (brew pays an
        // auto-update pass before the first byte; cask-class artifacts
        // reach GB scale), so they get 30 minutes; uninstalls only
        // remove files and stay at 3 minutes. The cap guards stuck
        // processes, not slow transfers.
        let (kind, timeout_secs) = if action == crate::cli::action::CliAction::Update {
            ("update", 1800u64)
        } else {
            ("uninstall", 180u64)
        };
        let (path, result) = self
            .run_queued_cli_action(tool.source, key, kind, &cmd, timeout_secs)
            .await;
        self.cli.active_actions.remove(key);
        // Clearing the action registration must have an event fallback:
        // a changeless rescan doesn't bump in apply_scan, and without
        // this the spinner would hang forever
        self.cli.bump_event();

        match result {
            Ok(()) => {
                // First the immediate backfill of this one tool's new
                // version (visible within seconds), then the full rescan
                // (takes seconds: shellenv + forensic big reads + full
                // PATH walk)
                self.refresh_cli_version_now(key, &path).await;
                self.run_cli_scan().await;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Action-execution core + the same-origin serial queue: acquire
    /// (same-family queuing) → begin log → spawn → end log; returns
    /// (PATH, result) for the caller's wrap-up reuse.
    ///
    /// Queue semantics:
    /// - **Slot-holding interval = the action's execution lifecycle**
    ///   (spawn through the log end broadcast) — the immediate version
    ///   backfill and the full rescan are deliberately left outside the
    ///   lane for wrap-up; the next queued action shouldn't wait out a
    ///   multi-second-to-multi-minute full scan;
    /// - **begin is emitted only at actual start**: queued actions emit
    ///   no fake start (the UI's v1 busy state is carried by
    ///   active_actions' request-time registration, not distinguishing
    ///   queued/running);
    /// - **Failures don't clog the queue**: the slot is released after
    ///   end regardless of outcome, and subsequent actions proceed as
    ///   usual.
    ///
    /// Sources not queued (action::ActionLane::of is None, e.g. Remove/
    /// standalone tools) always pass straight through.
    async fn run_queued_cli_action(
        &self,
        source: crate::cli::CliSource,
        key: &str,
        kind: &str,
        cmd: &crate::cli::action::ActionCommand,
        timeout_secs: u64,
    ) -> (String, Result<(), CliRunError>) {
        // Same-origin serial queue: same-family actions wait for the
        // slot here (None = unqueued source, straight through). The
        // permit is held until the function returns (after
        // end_action_log), released naturally — the immediate backfill
        // and full rescan wrap up outside the lane, not holding the
        // slot while the next action waits out a full scan
        let _lane = self.cli.action_lanes.acquire(source).await;
        let path = crate::shellenv::shell_path().await;
        self.cli.begin_action_log(key, kind);
        let cli = &self.cli;
        let sink_key = key.to_string();
        let result = Self::spawn_cli_action(cmd, &path, timeout_secs, true, move |bytes| {
            cli.append_action_log(&sink_key, &String::from_utf8_lossy(&bytes));
        })
        .await;
        self.cli.end_action_log(key, result.is_ok());
        (path, result)
    }

    /// Delete a standalone tool (**GUI entry only** — the same
    /// permission red line as update/uninstall): macOS **Trash**
    /// semantics (osascript asks Finder to move it into the Trash,
    /// recoverable).
    /// Eligibility (action::removable_standalone): only
    /// Standalone/Unknown without a package name — tools with a package
    /// manager to fall back on go through the uninstall matrix, not the
    /// Trash.
    ///
    /// Guards and wrap-up align with the action-command pattern: real
    /// PATH injection (osascript is a system binary, none of the
    /// unknown-binary side effects of the jconsole kind), kill_on_drop
    /// plus process-group kill, null stdin, 10s timeout (Finder moving one
    /// file takes no longer; busy-waiting past it means failure).
    /// **Never an rm fallback**: deletion is an irreversible-class
    /// destructive action (Trash recovers, rm doesn't); silently
    /// degrading an osascript failure into rm would smuggle the
    /// "undoable" promise into "irreversible" — a failure is a failure,
    /// reported in plain language for the user to retry. On success:
    /// the entry is removed from the manifest immediately
    /// (CliState::remove_tool, visible within seconds) + a full rescan
    /// wraps up (aligned with uninstall; the scan naturally no longer
    /// collects binaries already in the Trash) + the action-output
    /// archive (kind="remove", the existing long-lived failure-card
    /// shape).
    async fn run_cli_remove(
        self: Arc<Self>,
        key: &str,
        tool: &crate::cli::CliTool,
    ) -> Result<(), CliRunError> {
        if !crate::cli::action::removable_standalone(tool) {
            return Err(CliRunError::bare("remove_not_allowed"));
        }
        let cmd = crate::cli::action::trash_command(&tool.path)
            .ok_or_else(|| CliRunError::bare("remove_no_path"))?;

        if !self
            .cli
            .active_actions
            .insert_if_absent(key, crate::cli::action::CliAction::Remove)
        {
            return Err(CliRunError::bare("action_in_progress"));
        }
        self.cli.bump_event();

        let path = crate::shellenv::shell_path().await;
        self.cli.begin_action_log(key, "remove");
        let cli = &self.cli;
        let sink_key = key.to_string();
        // inject_proxy=false: trashing is a purely local Finder action,
        // no proxy injection — the shell dump for proxy resolution can
        // take seconds on first reach (SHELL_PROBE_TIMEOUT bottoms out
        // at 8s), which would eat the entire 10s removal budget
        let result = Self::spawn_cli_action(&cmd, &path, 10, false, move |bytes| {
            cli.append_action_log(&sink_key, &String::from_utf8_lossy(&bytes));
        })
        .await
        .map_err(|e| CliRunError {
            code: "trash_failed",
            detail: e.detail,
            hint: e.hint,
        });
        self.cli.end_action_log(key, result.is_ok());
        self.cli.active_actions.remove(key);
        // Clearing the action registration must have an event fallback:
        // a changeless rescan doesn't bump, and the spinner would hang
        self.cli.bump_event();

        match result {
            Ok(()) => {
                // Immediate manifest removal (manual layer kept: the
                // config survives a reinstall, same semantics as
                // uninstall)
                self.cli.remove_tool(key);
                // Rescan wrap-up (same chain as uninstall: derived
                // indexes like used_by are recomputed along the way).
                // Known boundary (a narrow race, deliberately unfixed):
                // if a scan happens to be in flight at the moment of
                // deletion, its apply_scan may replant the entry from a
                // "pre-Trash inventory" (ghost entry), naturally cleared
                // by the next scan — it only affects one refresh's
                // display; the file itself is never resurrected, so it
                // isn't a data problem
                self.run_cli_scan().await;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Immediate version backfill after a successful upgrade: probes
    /// only this one binary's `--version`, writes version in place and
    /// broadcasts at once. The full rescan takes seconds, and during
    /// the gap the detail page still shows the stale "local → latest"
    /// comparison, making users think the upgrade didn't take (real
    /// dws feedback). shell_path is reused from the action's execution;
    /// no extra shell spawn.
    async fn refresh_cli_version_now(&self, key: &str, path_env: &str) {
        let path = {
            let tools = self.cli.tools_snapshot();
            match tools.get(key) {
                Some(t) if !t.path.is_empty() => t.path.clone(),
                _ => return,
            }
        };
        if let Some(v) =
            crate::cli::scan::probe_version(&path, path_env, crate::cli::scan::PROBE_TIMEOUT).await
        {
            self.cli.set_version(key, v);
        }
    }

    /// Data source of the detail page's "subcommands" card: fetches
    /// `--help`/`-h` output on demand and parses subcommands (guards as
    /// with version probing; not part of the scan — the subprocess is
    /// spent only when the user actually opens the detail). Results are
    /// cached into the tool entry (Some(empty) persists too: pulled but
    /// nothing to parse means no retry); the card appears once the
    /// event flows back.
    pub async fn run_cli_help(self: Arc<Self>, key: &str) -> Result<String, CliRunError> {
        let tool = {
            let tools = self.cli.tools_snapshot();
            tools
                .get(key)
                .cloned()
                .ok_or_else(|| CliRunError::bare("tool_not_found"))?
        };
        if tool.path.is_empty() {
            return Err(CliRunError::bare("tool_no_binary"));
        }
        let path_env = crate::shellenv::shell_path().await;
        // The manual's full text is supplied verbatim (not parsed, not
        // cached): every open runs the three channels live (--help →
        // -h → help); the original text is the truth
        crate::cli::scan::capture_help(&tool.path, &path_env, 3)
            .await
            .ok_or_else(|| CliRunError::bare("help_unavailable"))
    }

    /// Execute a manual-layer custom command — **GUI entry only**.
    /// check: runs the user's configured check command, parses the
    /// version from its output into latest (driving the status
    /// comparison); a parse failure returns the raw first line for
    /// display, status untouched. update: runs the upgrade command, and
    /// on success rescans for the new version. The update branch also
    /// goes through the same-origin serial queue — a custom upgrade
    /// command may cross-write the same global directory as
    /// same-family package-manager actions; check is a read-only probe
    /// and isn't queued.
    pub async fn run_cli_user_command(
        self: Arc<Self>,
        key: &str,
        check: bool,
    ) -> Result<String, CliRunError> {
        let cmd = self
            .cli
            .user_command_for(key, check)
            .ok_or_else(|| CliRunError::bare("user_command_not_configured"))?;
        let is_update = !check;
        let path = crate::shellenv::shell_path().await;
        // A custom command names its binary by PATH, and the app's PATH is
        // the login shell's (shellenv) — a tool left in a previous node
        // version's global bin after an nvm switch is still listed (the
        // scan walks every version dir) but /bin/sh exits 127 on it.
        // Resolve argv[0] first: "update failed" is useless, the missing
        // name and where the scanned binary actually sits are actionable
        if let Some(head) = command_head_missing(&cmd, &path) {
            let kind = if is_update { "update" } else { "check" };
            let located = self
                .cli
                .tools_snapshot()
                .get(key)
                .map(|t| t.path.clone())
                .filter(|p| {
                    std::path::Path::new(p).file_name().and_then(|n| n.to_str()) == Some(&head)
                        && std::path::Path::new(p).exists()
                });
            let err = match located {
                Some(p) => CliRunError::with_detail("command_off_path", format!("{head}: {p}")),
                None => CliRunError::with_detail("command_not_found", head),
            };
            self.cli.begin_action_log(key, kind);
            self.cli
                .append_action_log(key, &format!("{}\n", err.detail));
            self.cli.end_action_log(key, false);
            return Err(err);
        }
        if is_update
            && !self
                .cli
                .active_actions
                .insert_if_absent(key, crate::cli::action::CliAction::Update)
        {
            return Err(CliRunError::bare("action_in_progress"));
        }
        if is_update {
            self.cli.bump_event();
        }
        let (path, result) = {
            // Same-origin serial queue (update only): entries already
            // gone (no source to get) or unqueued sources (standalone
            // tools — the norm for custom commands) always pass
            // straight through
            let lane_source = if is_update {
                self.cli.tools_snapshot().get(key).map(|t| t.source)
            } else {
                None
            };
            let _lane = match lane_source {
                Some(s) => self.cli.action_lanes.acquire(s).await,
                None => None,
            };
            let timeout = if is_update { 300 } else { 30 };
            // Action-output archive and broadcast: even a 30s check is
            // recorded (the full output beats the toast's first line)
            let kind = if is_update { "update" } else { "check" };
            self.cli.begin_action_log(key, kind);
            let cli = &self.cli;
            let sink_key = key.to_string();
            let r = Self::spawn_shell_command(&cmd, &path, timeout, move |bytes| {
                cli.append_action_log(&sink_key, &String::from_utf8_lossy(&bytes));
            })
            .await;
            self.cli.end_action_log(key, r.is_ok());
            (path, r)
        };
        if is_update {
            self.cli.active_actions.remove(key);
            // Clearing the action registration must have an event
            // fallback (a changeless rescan doesn't bump; the spinner
            // would hang)
            self.cli.bump_event();
        }
        match result {
            Ok(output) => {
                if check {
                    if let Some(v) = crate::cli::scan::parse_latest_version(&output) {
                        self.set_cli_latest(HashMap::from([(key.to_string(), Some(v.clone()))]));
                        self.cli.bump_event();
                        return Ok(v);
                    }
                } else {
                    // The self-upgrade rewrote the binary: immediate
                    // backfill first (visible within seconds), then the
                    // full rescan
                    self.refresh_cli_version_now(key, &path).await;
                    self.run_cli_scan().await;
                }
                let first = output.lines().next().unwrap_or("").trim();
                // Empty output stays empty — the caller localizes the empty case
                Ok(first.chars().take(120).collect())
            }
            Err(e) => Err(e),
        }
    }

    /// Run a one-line user command (/bin/sh -c; stdout+stderr merged on
    /// return; process-group kill against orphans — `run_child`:
    /// timeout killpg clears the whole group, grandchildren spawned by
    /// sh don't linger)
    async fn spawn_shell_command(
        cmd: &str,
        path_env: &str,
        timeout_secs: u64,
        on_chunk: impl FnMut(Vec<u8>) + Send,
    ) -> Result<String, CliRunError> {
        let mut proc = tokio::process::Command::new("/bin/sh");
        proc.arg("-c").arg(cmd).env("PATH", path_env);
        // Proxy environment injection: the user's custom check/update
        // commands run via /bin/sh (not a login shell, picking up no rc
        // injection), suffering the same ailment as package-manager
        // actions — commands that work in a terminal fail on a direct
        // connection inside the app; the same injection aligns with
        // terminal semantics
        for (k, v) in crate::proxy::child_env_vars().await {
            proc.env(k, v);
        }
        let out = match crate::cli::scan::run_child_streaming(proc, timeout_secs, on_chunk).await {
            crate::cli::scan::ChildRun::Done(out) => out,
            crate::cli::scan::ChildRun::Timeout => {
                return Err(CliRunError::with_detail(
                    "command_timeout",
                    format!("sh ({timeout_secs}s)"),
                ));
            }
            crate::cli::scan::ChildRun::SpawnFailed(e) => {
                return Err(CliRunError::with_detail(
                    "command_spawn_failed",
                    e.to_string(),
                ));
            }
        };
        let mut text = String::from_utf8_lossy(&out.stdout).to_string();
        let err = String::from_utf8_lossy(&out.stderr);
        if !err.trim().is_empty() {
            // The separator must not be skipped: when stdout lacks a
            // trailing newline the two segments glue into one line, and
            // a check command's "Current/Latest" two-line output would
            // parse as a single line with the wrong version taken
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&err);
        }
        if !out.success {
            let tail: String = text.lines().rev().take(5).collect::<Vec<_>>().join("\n");
            // Check/upgrade failures are usually network-layer problems (rate
            // limits / DNS pollution); recognize the shapes and attach a
            // hint code for the frontend to localize.
            let hint = network_failure_hint(&text);
            let mut detail = format!("exit code {}", out.code.unwrap_or(-1));
            if !tail.is_empty() {
                detail.push('\n');
                detail.push_str(&tail);
            }
            return Err(CliRunError {
                code: "command_exit_code",
                detail,
                hint,
            });
        }
        Ok(text)
    }

    /// Run one action command to completion (tail-truncated output
    /// returned; process-group kill against orphaned grandchildren on
    /// timeout — `run_child`: grandchildren spawned by npm/brew
    /// postinstall scripts must be cleared too).
    /// The timeout is the caller's choice: 180s for package-manager
    /// actions (brew upgrades can be slow), 10s for removal
    /// (osascript moving one file).
    async fn spawn_cli_action(
        cmd: &crate::cli::action::ActionCommand,
        path_env: &str,
        timeout_secs: u64,
        inject_proxy: bool,
        on_chunk: impl FnMut(Vec<u8>) + Send,
    ) -> Result<(), CliRunError> {
        let mut proc = tokio::process::Command::new(&cmd.program);
        proc.args(&cmd.args).env("PATH", path_env);
        // Proxy environment injection: npm/brew/cargo only understand
        // environment variables; a GUI's clean environment dies on
        // proxied networks with a direct connection (the root cause of
        // 3s in a terminal vs. a 180s app timeout); the injected value
        // = the Settings → Network three-state's current resolution
        // (Auto replicates the terminal environment).
        // inject_proxy=false lets purely local commands (the Trash
        // osascript) skip it — proxy resolution's shell dump has
        // seconds of latency, not to be spent on commands that never
        // touch the network
        if inject_proxy {
            for (k, v) in crate::proxy::child_env_vars().await {
                proc.env(k, v);
            }
        }
        let out = match crate::cli::scan::run_child_streaming(proc, timeout_secs, on_chunk).await {
            crate::cli::scan::ChildRun::Done(out) => out,
            crate::cli::scan::ChildRun::Timeout => {
                return Err(CliRunError::with_detail(
                    "command_timeout",
                    format!("{} ({timeout_secs}s)", cmd.program),
                ));
            }
            crate::cli::scan::ChildRun::SpawnFailed(e) => {
                return Err(CliRunError::with_detail(
                    "command_spawn_failed",
                    format!("{}: {e}", cmd.program),
                ));
            }
        };
        if out.success {
            return Ok(());
        }
        let tail = String::from_utf8_lossy(&out.stderr);
        let tail: String = tail.lines().rev().take(5).collect::<Vec<_>>().join("\n");
        // Same as spawn_shell_command: package-manager actions hit the same
        // network walls (registry / GitHub fetch failures) — attach a hint code.
        let hint = network_failure_hint(&tail);
        let mut detail = format!("{}: exit code {}", cmd.program, out.code.unwrap_or(-1));
        if !tail.is_empty() {
            detail.push('\n');
            detail.push_str(&tail);
        }
        Err(CliRunError {
            code: "command_exit_code",
            detail,
            hint,
        })
    }

    // ---------- Config management ----------

    /// Add a project; `config.id` is auto-generated when empty.
    /// Returns the final id.
    pub async fn add_project(&self, mut config: ProjectConfig) -> EngineResult<String> {
        if config.id.is_empty() {
            config.id = new_id();
        }
        let id = config.id.clone();
        if !valid_id(&id) {
            return Err(EngineError::Spawn(format!(
                "project id may only contain letters, digits, underscore or hyphen (max 64 chars): {id}"
            )));
        }
        if config.name.trim().is_empty() {
            return Err(EngineError::Spawn("project name must not be empty".into()));
        }
        config.stacks = crate::stacks::detect_stacks(std::path::Path::new(&config.path));
        let managed = self.new_managed(config);
        {
            let mut map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            if map.contains_key(&id) {
                return Err(EngineError::IdExists(id));
            }
            map.insert(id.clone(), managed);
        }
        self.order
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(id.clone());
        self.persist();
        self.notify_projects_changed();
        Ok(id)
    }

    /// Update a project's config (name/command/env vars etc.). A
    /// running service is unaffected; changes take effect on the next
    /// start.
    pub async fn update_project(&self, mut config: ProjectConfig) -> EngineResult<()> {
        // Same gate as add: the HTTP API is the first-class citizen and
        // can't rely on frontend form validation alone
        if config.name.trim().is_empty() {
            return Err(EngineError::Spawn("project name must not be empty".into()));
        }
        let m = self.get(&config.id)?;
        config.stacks = crate::stacks::detect_stacks(std::path::Path::new(&config.path));
        *m.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
        self.persist();
        self.notify_projects_changed();
        Ok(())
    }

    /// Remove a project: stops it first if running.
    pub async fn remove_project(&self, id: &str) -> EngineResult<()> {
        let m = self.take(id)?;
        let _ = stop_inner(&self.events_tx, m.clone(), self.grace()).await; // ignore NotRunning when not running
        if let Some(p) = &m.logs {
            p.remove_file(); // the project is gone; remove its log file too
        }
        self.runtime_hints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        // Live-health data cleared along with it: sample rings/tree/
        // probes vanish with the project, events filtered out of the
        // global ring (old lines in the event file stay put and age out
        // via compaction)
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.proc_rows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.probes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| e.project_id != id);
        self.persist();
        self.notify_projects_changed();
        Ok(())
    }

    pub fn list(&self) -> Vec<ServiceSnapshot> {
        let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
        self.order
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|id| map.get(id))
            .map(|m| ServiceSnapshot {
                config: m.config.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                state: m.current_state(),
            })
            .collect()
    }

    pub fn state_of(&self, id: &str) -> EngineResult<crate::types::ServiceState> {
        Ok(self.get(id)?.current_state())
    }

    // ---------- Lifecycle ----------

    /// Start a service. `by` attributes the operator
    /// (GUI/API/MCP/system) into the detail page's activity timeline.
    pub async fn start(&self, id: &str, by: Actor) -> EngineResult<crate::types::ServiceState> {
        let m = self.get(id)?;
        let _g = m.op.lock().await;
        let result = start_service(&self.events_tx, &self.logs_tx, &m).await;
        match &result {
            Ok(_) => self.record_event(id, by, "start", None),
            Err(e) => self.record_event(id, by, "start", Some(short_detail(&e.to_string()))),
        }
        if result.is_ok() {
            // persist derives the adoption hints: however the app exits,
            // survivors can be reclaimed after restart
            self.persist();
        }
        result
    }

    pub async fn stop(&self, id: &str, by: Actor) -> EngineResult<crate::types::ServiceState> {
        let m = self.get(id)?;
        let state = stop_inner(&self.events_tx, m, self.grace()).await;
        match &state {
            Ok(_) => self.record_event(id, by, "stop", None),
            // "Stop" while not running is a no-op and stays out of the
            // timeline; real failures like timeouts are recorded
            Err(e) if !matches!(e, EngineError::NotRunning | EngineError::Starting) => {
                self.record_event(id, by, "stop", Some(short_detail(&e.to_string())))
            }
            _ => {}
        }
        // Lazy persistence: clears the adoption hints and also writes
        // the access entry learned from logs
        self.persist();
        state
    }

    pub async fn restart(&self, id: &str, by: Actor) -> EngineResult<crate::types::ServiceState> {
        // Internally goes through the raw versions: one restart is one
        // timeline action, not a stop+start pair
        if let Err(EngineError::NotRunning | EngineError::Starting) = self.stop_raw(id).await {
            // Also allow a direct restart while an Error state's residual
            // waiter hasn't landed yet
        }
        let result = self.start_raw(id).await;
        match &result {
            Ok(_) => self.record_event(id, by, "restart", None),
            Err(e) => self.record_event(id, by, "restart", Some(short_detail(&e.to_string()))),
        }
        result
    }

    /// Batch-restart the currently running services (Settings →
    /// Network "restart N services"): one by one, serially (concurrent
    /// restarts would saturate CPU and contend on ports together;
    /// serial also best matches the semantics of the user clicking
    /// each one). Returns (success count, failed (name, error)); 0
    /// when none run.
    pub async fn restart_running(&self, by: Actor) -> (usize, Vec<(String, String)>) {
        let running: Vec<(String, String)> = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            let order = self.order.lock().unwrap_or_else(|e| e.into_inner());
            order
                .iter()
                .filter_map(|id| {
                    let m = map.get(id)?;
                    let cfg = m.config.lock().unwrap_or_else(|e| e.into_inner());
                    matches!(m.current_state().status, ServiceStatus::Running)
                        .then(|| (id.clone(), cfg.name.clone()))
                })
                .collect()
        };
        let mut ok = 0;
        let mut failed = Vec::new();
        for (id, name) in running {
            match self.restart(&id, by).await {
                Ok(_) => ok += 1,
                Err(e) => failed.push((name, e.to_string())),
            }
        }
        (ok, failed)
    }

    /// A start that stays out of the timeline (used by restart
    /// internally, and by auto-restart paths should run_metrics_watch's
    /// state flips get their own attribution policy)
    async fn start_raw(&self, id: &str) -> EngineResult<crate::types::ServiceState> {
        let m = self.get(id)?;
        let _g = m.op.lock().await;
        let state = start_service(&self.events_tx, &self.logs_tx, &m).await?;
        self.persist();
        Ok(state)
    }

    async fn stop_raw(&self, id: &str) -> EngineResult<crate::types::ServiceState> {
        let m = self.get(id)?;
        let state = stop_inner(&self.events_tx, m, self.grace()).await;
        self.persist();
        state
    }

    /// Stop all running/starting services (cleanup before host exit,
    /// preventing orphan processes hogging ports). Stops run
    /// concurrently without blocking each other; not-running ones skip
    /// automatically.
    pub async fn stop_all(&self) {
        let targets: Vec<Arc<Managed>> = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            // Terminal states may still hold pending auto-restarts;
            // stopping each also cancels those tasks.
            map.values().cloned().collect()
        };
        if targets.is_empty() {
            return;
        }
        let grace = self.grace();
        let mut set = tokio::task::JoinSet::new();
        for m in targets {
            let tx = self.events_tx.clone();
            set.spawn(async move { stop_inner(&tx, m, grace).await });
        }
        while let Some(res) = set.join_next().await {
            let _ = res;
        }
        // pgids cleared after stopping; the derived adoption hints
        // vanish with them
        self.persist();
    }

    /// Fast stop on the app-exit path: signal only, no waiting for the
    /// terminal state (SIGKILL after a short grace). stop_all's full
    /// semantics (terminal-state confirmation + archive cleanup) are
    /// pure waste for "the process is about to exit" — SIGTERM-ignoring
    /// services once dragged Cmd+Q into ~9s of unresponsiveness
    pub async fn halt_all(&self) {
        let targets: Vec<Arc<Managed>> = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            map.values().cloned().collect()
        };
        let grace = Duration::from_millis(1500);
        let mut set = tokio::task::JoinSet::new();
        for m in targets {
            set.spawn(async move { crate::service::halt_service(&m, grace).await });
        }
        while let Some(res) = set.join_next().await {
            let _ = res;
        }
    }

    /// Clear a project's logs: memory ring + log file together (for
    /// the UI's "Clear" / Agent cleanup)
    pub fn clear_logs(&self, id: &str) -> EngineResult<()> {
        let m = self.get(id)?;
        m.ring.clear();
        if let Some(p) = &m.logs {
            p.truncate();
        }
        Ok(())
    }

    /// Take a project's most recent n log lines (oldest → newest)
    pub fn tail_logs(&self, id: &str, n: usize) -> EngineResult<Vec<crate::types::LogLine>> {
        Ok(self.get(id)?.ring.last_n(n))
    }

    // ---------- Live health (detail page right panel:
    // resources/probes/activity) ----------

    /// Record one activity event: memory ring + append to disk. IO
    /// failures are silent (persistence never affects the main flow)
    fn record_event(&self, project_id: &str, actor: Actor, action: &str, detail: Option<String>) {
        let ev = AuditEvent {
            ts_ms: crate::types::now_ms(),
            project_id: project_id.to_string(),
            actor,
            action: action.to_string(),
            detail,
        };
        {
            let mut ring = self.events.lock().unwrap_or_else(|e| e.into_inner());
            if ring.len() == EVENTS_RING_CAP {
                ring.pop_front();
            }
            ring.push_back(ev.clone());
        }
        if let Some(log) = &self.events_log {
            log.append(&ev);
        }
    }

    /// A project's most recent n activity events (oldest → newest)
    pub fn recent_events(&self, id: &str, n: usize) -> Vec<AuditEvent> {
        let all: Vec<AuditEvent> = self
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|e| e.project_id == id)
            .cloned()
            .collect();
        let skip = all.len().saturating_sub(n);
        all.into_iter().skip(skip).collect()
    }

    /// Live-health backfill for the detail page: full history on open
    /// (curves/process tree/probes/activity), no warm-up. The frontend
    /// then polls the same endpoint every 3s — history belongs to the
    /// engine, so views may destroy and rebuild freely when switching
    /// tabs or returning to the gallery without breaking the curves.
    /// The process tree is returned only while running; the sample ring
    /// survives stops (the "last curve before stopping" has diagnostic
    /// value)
    pub fn live_detail(&self, id: &str) -> EngineResult<LiveDetail> {
        let m = self.get(id)?;
        let running = matches!(m.current_state().status, ServiceStatus::Running);
        let metrics = Self::ring_tail(
            &self.metrics.lock().unwrap_or_else(|e| e.into_inner()),
            id,
            METRICS_RING_CAP,
        );
        let probes = Self::ring_tail(
            &self.probes.lock().unwrap_or_else(|e| e.into_inner()),
            id,
            PROBE_RING_CAP,
        );
        let processes = if running {
            self.proc_rows
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(id)
                .cloned()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(LiveDetail {
            metrics,
            processes,
            probes,
            events: self.recent_events(id, 50),
        })
    }

    /// Ring-tail read (oldest → newest)
    fn ring_tail<T: Clone>(map: &HashMap<String, VecDeque<T>>, id: &str, n: usize) -> Vec<T> {
        map.get(id)
            .map(|q| q.iter().rev().take(n).rev().cloned().collect())
            .unwrap_or_default()
    }

    /// Live-health watcher task: launched by the host into the async
    /// runtime (spawned by the GUI shell after setup). One loop, three
    /// jobs:
    /// ① every 3s, sample resources of running projects (tree totals +
    ///    process rows) and advance the rings;
    /// ② roughly every 9s, run one HTTP probe against running projects
    ///    with a configured access entry;
    /// ③ subscribe to state/config events and record engine-autonomous
    ///    behavior (crash/self-exit/learned entry) into the activity
    ///    log — GUI/API/MCP actions are attributed by their own call
    ///    sites; this covers only the engine's own.
    pub async fn run_metrics_watch(self: Arc<Self>) {
        let mut ev_rx = self.subscribe_events();
        let mut cfg_rx = self.subscribe_config_events();
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // no_proxy: the probe target is always a local service
        // (127.0.0.1) and must never be hijacked by environment proxies
        // like http_proxy — a proxy's 502 on the return path would
        // misreport healthy services as broken and skew latency
        // (observed running dev under a proxied shell; the probe unit
        // test failed the same way, confirming it)
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .no_proxy()
            .build()
            .ok();
        let mut last_status: HashMap<String, ServiceStatus> = HashMap::new();
        let mut tick_count: u64 = 0;
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    tick_count += 1;
                    self.metrics_tick();
                    if tick_count.is_multiple_of(3) {
                        self.probe_tick(http.as_ref()).await;
                    }
                }
                ev = ev_rx.recv() => match ev {
                    Ok(ev) => self.audit_state_change(ev, &mut last_status),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                cfg = cfg_rx.recv() => match cfg {
                    Ok(cfg) => {
                        // Auto-detected access entry: the detail carries
                        // only the port segment (:5173); the full address
                        // lives in the config
                        let detail = cfg.url.as_ref().map(|u| {
                            u.rsplit(':')
                                .next()
                                .map(|p| format!(":{p}"))
                                .unwrap_or_else(|| u.clone())
                        });
                        self.record_event(&cfg.project_id, Actor::System, "learn_url", detail);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    }

    /// One resource-sampling round: running projects only; the process
    /// table is untouched when nothing runs (idle costs nothing). CPU
    /// deltas need the previous frame of the whole table, so refreshing
    /// only the target trees is impossible (a sysinfo sampling limit)
    fn metrics_tick(&self) {
        let targets: Vec<(String, u32)> = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            map.values()
                .filter_map(|m| {
                    if m.current_state().status != ServiceStatus::Running {
                        return None;
                    }
                    let pgid = (*m.running_pg.lock().unwrap_or_else(|e| e.into_inner()))?;
                    let id = m
                        .config
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .id
                        .clone();
                    Some((id, pgid))
                })
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let mut sys = self.sys.lock().unwrap_or_else(|e| e.into_inner());
        sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
        let mut metrics = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows = self.proc_rows.lock().unwrap_or_else(|e| e.into_inner());
        for (id, pgid) in targets {
            match sample_tree(&sys, sysinfo::Pid::from_u32(pgid)) {
                Some((stats, tree)) => {
                    let q = metrics.entry(id.clone()).or_default();
                    if q.len() == METRICS_RING_CAP {
                        q.pop_front();
                    }
                    q.push_back(MetricsSample {
                        ts_ms: crate::types::now_ms(),
                        cpu_percent: stats.cpu_percent,
                        mem_bytes: stats.mem_bytes,
                    });
                    rows.insert(id, tree);
                }
                // Leader momentarily invisible (the instant of a crash):
                // the tree clears, the sample ring stays — "the last
                // stretch of curve before stopping" has diagnostic
                // value
                None => {
                    rows.remove(&id);
                }
            }
        }
    }

    /// One access-probe round: GET the access entry; status code +
    /// latency enter the ring. Connection failures and 4xx/5xx are both
    /// recorded (connects-but-500 and connection-refused are two
    /// different signals)
    async fn probe_tick(&self, http: Option<&reqwest::Client>) {
        let Some(http) = http else {
            return;
        };
        let targets: Vec<(String, String)> = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            map.values()
                .filter_map(|m| {
                    if m.current_state().status != ServiceStatus::Running {
                        return None;
                    }
                    let cfg = m.config.lock().unwrap_or_else(|e| e.into_inner());
                    let url = cfg.url.clone()?;
                    Some((cfg.id.clone(), url))
                })
                .collect()
        };
        for (id, url) in targets {
            let started = Instant::now();
            let result = http.get(&url).send().await;
            let latency_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
            let record = match result {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    ProbeRecord {
                        ts_ms: crate::types::now_ms(),
                        ok: status < 400,
                        status: Some(status),
                        latency_ms,
                        error: None,
                    }
                }
                Err(e) => ProbeRecord {
                    ts_ms: crate::types::now_ms(),
                    ok: false,
                    status: None,
                    latency_ms,
                    error: Some(short_detail(&e.to_string())),
                },
            };
            let mut probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            let q = probes.entry(id).or_default();
            if q.len() == PROBE_RING_CAP {
                q.pop_front();
            }
            q.push_back(record);
        }
    }

    /// State events → engine-autonomous archiving (crash/self-exit).
    /// User and Agent actions are attributed at their start/stop/
    /// restart call sites; this covers only the engine's own:
    /// - a stop in flight / an adopted session's terminal state: the
    ///   action site already recorded it (adopted crashes in
    ///   adopt_watch_tick);
    /// - spawn failure (fixed message prefix): the start action carries
    ///   its own failure detail, no separate crash record;
    /// - automatic recovery records no separate event: non-adopted
    ///   restarts don't pass through engine.start, so "automatic" vs.
    ///   "manual" can't be reliably distinguished — dropped per the
    ///   "only confident attributions" principle (the status badge
    ///   already reflects the recovered Running).
    fn audit_state_change(&self, ev: ServiceEvent, last: &mut HashMap<String, ServiceStatus>) {
        let prev = last.insert(ev.project_id.clone(), ev.state.status);
        if prev == Some(ev.state.status) {
            return; // no flip, no record
        }
        let managed = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&ev.project_id).cloned()
        };
        let Some(m) = managed else {
            return; // project already deleted
        };
        if m.stop_req.load(Ordering::SeqCst) || m.adopted.load(Ordering::SeqCst) {
            return;
        }
        match ev.state.status {
            ServiceStatus::Error => {
                // For spawn failures "the start action already carries
                // the failure detail"; judged by the structured
                // attribution (the old implementation matched the
                // Chinese message prefix — any copy change broke the
                // suppression)
                let is_spawn_fail = ev.state.fail_reason.as_ref() == Some(&FailReason::SpawnFailed);
                if !is_spawn_fail {
                    self.record_event(
                        &ev.project_id,
                        Actor::System,
                        "crash",
                        ev.state.message.map(|msg| short_detail(&msg)),
                    );
                }
            }
            ServiceStatus::Stopped => {
                let detail = ev.state.exit_code.map(|c| format!("exit {c}"));
                self.record_event(&ev.project_id, Actor::System, "exit", detail);
            }
            _ => {}
        }
    }

    // ---------- Internals ----------

    fn get(&self, id: &str) -> EngineResult<Arc<Managed>> {
        self.services
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound(id.to_string()))
    }

    fn take(&self, id: &str) -> EngineResult<Arc<Managed>> {
        let m = self
            .services
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
            .ok_or_else(|| EngineError::NotFound(id.to_string()))?;
        self.order
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|x| x != id);
        // Detach flag: blocks in-flight auto-restart tasks from reviving
        // the deleted project
        m.detach();
        Ok(m)
    }

    fn grace(&self) -> Duration {
        Duration::from_millis(self.stop_grace_ms.load(Ordering::SeqCst))
    }

    /// Broadcast a project-set structure change (silent with no
    /// subscribers)
    fn notify_projects_changed(&self) {
        let _ = self.projects_changed_tx.send(());
    }

    fn persist(&self) {
        let Some(path) = &self.persist_path else {
            return;
        };
        // Mutex over the whole "write tmp → fsync → rename": different
        // projects' start/stop reach here concurrently, and when two
        // tasks interleave writes to the same tmp file, the rename may
        // commit a half-archive truncated by the latter
        let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (projects, runtime) = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            let order = self.order.lock().unwrap_or_else(|e| e.into_inner());
            let mut projects = Vec::with_capacity(order.len());
            let mut runtime = HashMap::new();
            for id in order.iter() {
                let Some(m) = map.get(id) else { continue };
                projects.push(m.config.lock().unwrap_or_else(|e| e.into_inner()).clone());
                // Adoption hints derive from live processes (single
                // source of truth): any persist naturally reflects the
                // latest pgid — auto-restart group swaps, adoption and
                // start/stop need no separate bookkeeping
                let st = m.current_state();
                let pgid = *m.running_pg.lock().unwrap_or_else(|e| e.into_inner());
                if matches!(st.status, ServiceStatus::Running | ServiceStatus::Starting)
                    && let Some(pgid) = pgid
                {
                    runtime.insert(
                        id.clone(),
                        crate::types::RuntimeHint {
                            pgid,
                            started_at_ms: st.started_at_ms.unwrap_or_else(crate::types::now_ms),
                        },
                    );
                }
            }
            (projects, runtime)
        };

        let store = PersistedStore {
            version: 1,
            projects,
            runtime,
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        // Serialization failure leaves the old file untouched; the temp
        // file is fsynced before the rename — no empty archive on power
        // loss, and rename atomicity guarantees readers always see
        // either the complete old archive or the complete new one
        if let Ok(json) = serde_json::to_string_pretty(&store)
            && let Ok(mut f) = std::fs::File::create(&tmp)
            && f.write_all(json.as_bytes()).is_ok()
            && f.sync_all().is_ok()
            && std::fs::rename(&tmp, path).is_ok()
        {
            let _ = std::fs::File::open(path).and_then(|f| f.sync_all());
        }
    }

    /// Claim surviving processes: process groups launched by the
    /// previous run and still alive after the app exited, adopted in
    /// the Running state once identity is verified — stop/start, port
    /// probing and resource sampling share the same pgid and all keep
    /// working.
    /// Identity check = the process group is alive AND some member's
    /// working directory matches the project path (guarding against pid
    /// reuse misidentification).
    /// Synchronous implementation: load runs in the shell's setup (no
    /// async runtime); lsof runs once per candidate hint.
    /// runtime_hints serve only the load-time decision; runtime hints
    /// always derive from live processes (see persist).
    pub fn adopt_survivors(&self) -> usize {
        let hints: Vec<(String, crate::types::RuntimeHint)> = self
            .runtime_hints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut adopted = 0usize;
        for (id, hint) in hints {
            let managed = {
                let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
                map.get(&id).cloned()
            };
            let Some(m) = managed else {
                continue; // project deleted: don't adopt
            };
            if !matches!(
                m.current_state().status,
                ServiceStatus::Stopped | ServiceStatus::Error
            ) {
                continue; // defensive: never touch one already running
            }
            if !crate::service::group_alive(hint.pgid) {
                continue; // process group gone: stale hint
            }
            let path = m
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .path
                .clone();
            if !group_cwd_matches(hint.pgid, &path) {
                continue; // alive but the directory doesn't match: pid reuse or someone else's group
            }
            *m.running_pg.lock().unwrap_or_else(|e| e.into_inner()) = Some(hint.pgid);
            m.adopted.store(true, Ordering::SeqCst);
            let mut st = m.build_state(ServiceStatus::Running, Some(hint.pgid), None, None, None);
            // Keep the real start time: adoption is not a fresh start
            st.started_at_ms = Some(hint.started_at_ms);
            crate::service::publish(&self.events_tx, &m, st);
            self.record_event(
                &id,
                Actor::System,
                "adopt",
                Some(format!("pgid {}", hint.pgid)),
            );
            adopted += 1;
        }
        // Persist unconditionally once: the derivation logic naturally
        // flushes dead hints and deleted projects out of the runtime
        // section
        self.persist();
        adopted
    }

    /// Adoption watchdog: launched by the host into the async runtime
    /// (spawned by the GUI shell after setup).
    /// Periodically does two things: ① an adopted process dying on its
    /// own → land Error with the native waiter semantics and restart
    /// per RestartPolicy (NoTerm behaves identically before and after
    /// adoption); ② persist whenever the derived adoption hints (pgid
    /// snapshots) change — auto-restart group swaps land in the archive
    /// within 2s at most.
    pub async fn run_adopt_watch(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_flushed: Option<HashMap<String, crate::types::RuntimeHint>> = None;
        loop {
            tick.tick().await;
            self.adopt_watch_tick(&mut last_flushed).await;
        }
    }

    async fn adopt_watch_tick(
        self: &Arc<Self>,
        last_flushed: &mut Option<HashMap<String, crate::types::RuntimeHint>>,
    ) {
        let managed_list: Vec<Arc<Managed>> = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            map.values().cloned().collect()
        };
        for m in &managed_list {
            let _guard = m.op.lock().await;
            if !m.adopted.load(Ordering::SeqCst) {
                continue;
            }
            let st = m.current_state();
            if st.status != ServiceStatus::Running {
                continue; // terminal state already landed via stop/watchdog
            }
            let id = m
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .id
                .clone();
            let Some(pgid) = *m.running_pg.lock().unwrap_or_else(|e| e.into_inner()) else {
                continue;
            };
            if crate::service::group_alive(pgid) {
                continue;
            }
            if m.stop_req.load(Ordering::SeqCst) {
                continue; // stop_service in flight; it publishes the terminal state
            }
            // Unexpected death: aligned with the native waiter's crash
            // budget and restart eligibility
            m.running_pg
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let uptime_ms = crate::types::now_ms()
                .saturating_sub(st.started_at_ms.unwrap_or_else(crate::types::now_ms));
            if uptime_ms >= crate::service::FAST_CRASH_WINDOW_MS {
                m.restart_streak.store(0, Ordering::SeqCst);
            }
            let streak = m.restart_streak.fetch_add(1, Ordering::SeqCst) + 1;
            let policy = m.config.lock().unwrap_or_else(|e| e.into_inner()).restart;
            let eligible = !matches!(policy, crate::types::RestartPolicy::Never);
            let gave_up = eligible && streak > crate::service::MAX_FAST_RESTARTS;
            // The status side emits only the code (copy rendered by the
            // frontend); the human-readable text stays for the timeline
            // event's detail
            let fail_reason = if gave_up {
                Some(FailReason::CrashLoop { attempts: streak })
            } else {
                Some(FailReason::UnexpectedExit)
            };
            let timeline_detail = if gave_up {
                Some(format!(
                    "crash loop: {streak} consecutive exits, auto-restart disabled"
                ))
            } else {
                Some("process exited unexpectedly (adopted session)".to_string())
            };
            crate::service::publish(
                &self.events_tx,
                m,
                m.build_state(ServiceStatus::Error, None, None, None, fail_reason),
            );
            // A crash of an adopted session: run_metrics_watch yields
            // on adopted terminal states (it can't distinguish user
            // stops), so it's recorded here under the engine's identity
            self.record_event(
                &id,
                Actor::System,
                "crash",
                timeline_detail.map(|msg| short_detail(&msg)),
            );
            if !eligible || gave_up {
                continue;
            }
            // Verify the generation and start inside the same op lock;
            // manual start/stop or deletion cancels the old task.
            let engine = Arc::clone(self);
            let m = Arc::clone(m);
            let epoch = m.control_epoch.load(Ordering::SeqCst);
            let delay = m.restart_delay_ms.load(Ordering::SeqCst);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let _guard = m.op.lock().await;
                if m.detached.load(Ordering::SeqCst)
                    || m.control_epoch.load(Ordering::SeqCst) != epoch
                {
                    return;
                }
                let result = start_service(&engine.events_tx, &engine.logs_tx, &m).await;
                match result {
                    Ok(_) => {
                        engine.record_event(&id, Actor::System, "start", None);
                        engine.persist();
                    }
                    Err(e) => engine.record_event(
                        &id,
                        Actor::System,
                        "start",
                        Some(short_detail(&e.to_string())),
                    ),
                }
            });
        }

        // Persist whenever the derived-hint snapshot changes (group
        // swaps, adoption, start/stop all change it)
        let current: HashMap<String, crate::types::RuntimeHint> = managed_list
            .iter()
            .filter_map(|m| {
                let st = m.current_state();
                if !matches!(st.status, ServiceStatus::Running | ServiceStatus::Starting) {
                    return None;
                }
                let pgid = {
                    let guard = m.running_pg.lock().unwrap_or_else(|e| e.into_inner());
                    match *guard {
                        Some(pgid) => pgid,
                        None => return None,
                    }
                };
                let id = m
                    .config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .id
                    .clone();
                Some((
                    id,
                    crate::types::RuntimeHint {
                        pgid,
                        started_at_ms: st.started_at_ms.unwrap_or_else(crate::types::now_ms),
                    },
                ))
            })
            .collect();
        if last_flushed.as_ref() != Some(&current) {
            self.persist();
            *last_flushed = Some(current);
        }
    }
}

/// Free-function version of stop: with an Arc<Managed> in hand it can
/// be stopped (removal stops an entry already plucked from the table)
async fn stop_inner(
    events_tx: &broadcast::Sender<ServiceEvent>,
    m: Arc<Managed>,
    grace: Duration,
) -> EngineResult<crate::types::ServiceState> {
    let _g = m.op.lock().await;
    stop_service(events_tx, &m, grace).await
}

/// Caller-supplied id constraints: the log file name (logs/<id>.log)
/// and URL path segments are built from it, so it's restricted to
/// letters/digits/underscore/hyphen, ≤64 chars — no path escapes, no
/// routing ambiguity
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Truncation for activity-event details: the timeline is an overview,
/// not a log — long content belongs in the detail logs
fn short_detail(s: &str) -> String {
    s.chars().take(160).collect()
}

/// Structured error for the CLI run paths (help fetch, package-manager
/// actions, user-defined commands, standalone removal). The engine emits
/// machine codes only: `code` maps to a frontend i18n key
/// (`errors.<camelCase>`), `detail` is language-neutral technical context
/// interpolated as `{detail}`, and `hint` is an optional network-cause code
/// (see [`network_failure_hint`]) the frontend appends to the message.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CliRunError {
    pub code: &'static str,
    pub detail: String,
    pub hint: Option<&'static str>,
}

impl CliRunError {
    fn bare(code: &'static str) -> Self {
        Self {
            code,
            detail: String::new(),
            hint: None,
        }
    }

    fn with_detail(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            hint: None,
        }
    }
}

/// argv[0] of a one-line shell command that PATH cannot resolve — the
/// first token after any leading `NAME=value` assignments, quotes
/// stripped; a token with a slash is checked as a path (`~/` expanded).
/// Shell builtins and control words are not binaries and pass. None =
/// resolvable, or not a plain command (then /bin/sh is the judge).
fn command_head_missing(cmd: &str, path_env: &str) -> Option<String> {
    const BUILTINS: &[&str] = &[
        "cd", "export", "if", "for", "while", "set", "source", ".", "(", "{", ":", "eval", "exec",
        "command", "test", "[",
    ];
    let head = cmd
        .split_whitespace()
        .find(|tok| !is_env_assignment(tok))?
        .trim_matches(|c| c == '"' || c == '\'')
        .to_string();
    if head.is_empty() || BUILTINS.contains(&head.as_str()) {
        return None;
    }
    let found = if head.contains('/') {
        let expanded = match head.strip_prefix("~/") {
            Some(rest) => std::env::var("HOME")
                .map(|h| std::path::PathBuf::from(h).join(rest))
                .unwrap_or_else(|_| std::path::PathBuf::from(&head)),
            None => std::path::PathBuf::from(&head),
        };
        expanded.is_file()
    } else {
        path_env
            .split(':')
            .filter(|d| !d.is_empty())
            .any(|d| std::path::Path::new(d).join(&head).is_file())
    };
    (!found).then_some(head)
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((name, _)) = tok.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Maps high-confidence network-failure shapes in command output to a
/// machine-readable cause code. Raw stderr tails are unreadable for regular
/// users ("keeps failing with no clue why"); the frontend localizes the code
/// into an actionable hint. Matching is deliberately conservative — only a
/// domain marker combined with a distinctive error shape qualifies, because a
/// wrong hint hurts trust more than a missing one. Shared by both execution
/// paths (user-defined commands / package-manager actions).
///
/// Copy discipline for the localized hint text: plain-language users only —
/// say what happened and what to do next; no API/token/env-var vocabulary
/// (developer-facing diagnostics live here and in githost.rs).
fn network_failure_hint(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    // GitHub rate limiting: domain marker + 403/rate limit. The unauthenticated
    // quota is per-IP and shared-exhausts easily on shared egress IPs.
    if lower.contains("api.github.com") && (lower.contains("403") || lower.contains("rate limit")) {
        return Some("github_rate_limit");
    }
    // Refused connection to localhost: the classic DNS-pollution-to-127.0.0.1 shape
    if lower.contains("127.0.0.1") && lower.contains("connection refused") {
        return Some("dns_hijack");
    }
    // Name resolution failure (curl / Go / Rust client wordings)
    if lower.contains("could not resolve host")
        || lower.contains("no such host")
        || lower.contains("nodename nor servname")
        || lower.contains("temporary failure in name resolution")
    {
        return Some("resolve_failed");
    }
    None
}

/// Whether any member of the process group has a working directory
/// matching the project path (adoption identity check).
/// Spawns start with the project path as cwd — the directory is the
/// identity; returns false when lsof has no match.
fn group_cwd_matches(pgid: u32, path: &str) -> bool {
    let Ok(out) = std::process::Command::new(crate::service::lsof_path())
        .args(["-a", "-nP", "-w", &format!("-g{pgid}"), "-d", "cwd", "-Fn"])
        .output()
    else {
        return false;
    };
    // lsof reports symlink-resolved real paths (e.g. /tmp →
    // /private/tmp); the config path is canonicalized the same way
    // first
    let want = match std::fs::canonicalize(path) {
        Ok(p) => p.to_string_lossy().trim_end_matches('/').to_string(),
        Err(_) => path.trim_end_matches('/').to_string(),
    };
    String::from_utf8_lossy(&out.stdout).lines().any(|line| {
        line.strip_prefix('n')
            .is_some_and(|p| p.trim_end_matches('/') == want)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::action::CliAction;
    use crate::types::RestartPolicy;

    fn cfg(id: &str, command: &str) -> crate::types::ProjectConfig {
        crate::types::ProjectConfig {
            id: id.into(),
            name: id.into(),
            note: None,
            path: "/tmp".into(),
            command: command.into(),
            env: Default::default(),
            url: None,
            url_auto: false,
            no_ui: false,
            restart: RestartPolicy::Never,
            tags: Vec::new(),
            stacks: Vec::new(),
        }
    }

    async fn wait_status(engine: &Engine, id: &str, pred: impl Fn(ServiceStatus) -> bool) {
        for _ in 0..200 {
            if let Ok(st) = engine.state_of(id)
                && pred(st.status)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        panic!("timed out waiting for status");
    }

    /// argv[0] resolution mirrors what /bin/sh does with the same PATH:
    /// leading assignments skipped, quotes stripped, slash paths checked
    /// directly, builtins never reported
    #[test]
    fn command_head_resolution_mirrors_sh() {
        let path = "/usr/bin:/bin";
        assert_eq!(command_head_missing("ls -la", path), None);
        assert_eq!(command_head_missing("FOO=1 BAR=x ls", path), None);
        assert_eq!(command_head_missing("\"ls\" -1", path), None);
        assert_eq!(command_head_missing("/bin/ls", path), None);
        assert_eq!(command_head_missing("cd /tmp && ls", path), None);
        assert_eq!(command_head_missing("", path), None);
        assert_eq!(
            command_head_missing("nt-no-such-bin-xyz upgrade", path).as_deref(),
            Some("nt-no-such-bin-xyz")
        );
        assert_eq!(
            command_head_missing("/nope/never/bin --flag", path).as_deref(),
            Some("/nope/never/bin")
        );
        assert_eq!(
            command_head_missing("curl -fsSL 'https://x' | bash", "/nowhere").as_deref(),
            Some("curl")
        );
    }

    /// Network-failure cause codes: high-confidence shapes of rate
    /// limiting/DNS pollution/resolution failure get actionable hints;
    /// ordinary failures aren't misreported
    #[test]
    fn network_failure_hint_matches_known_shapes() {
        // A real opencode upgrade error (GitHub API 403 rate limit)
        assert_eq!(
            network_failure_hint(
                "Error: Unexpected error\nStatusCode: non 2xx status code (403 GET https://api.github.com/repos/anomalyco/opencode/releases/latest)"
            ),
            Some("github_rate_limit")
        );
        // DNS pollution: connection to 127.0.0.1 refused (both Go/curl
        // wordings)
        assert_eq!(
            network_failure_hint("dial tcp 127.0.0.1:443: connect: connection refused"),
            Some("dns_hijack")
        );
        assert_eq!(
            network_failure_hint(
                "Failed to connect to github.com port 443 after 202 ms: Couldn't connect to 127.0.0.1: Connection refused"
            ),
            Some("dns_hijack")
        );
        // Domain resolution failure (both curl / Go wordings)
        assert_eq!(
            network_failure_hint("curl: (6) Could not resolve host: api.github.com"),
            Some("resolve_failed")
        );
        assert_eq!(
            network_failure_hint("dial tcp: lookup api.github.com: no such host"),
            Some("resolve_failed")
        );
        // Ordinary failures: no false positives (a wrong hint hurts
        // trust more than a missing one)
        assert!(network_failure_hint("error: command not found: foo").is_none());
        assert!(network_failure_hint("npm ERR! code ELIFECYCLE").is_none());
        // A 403 without the domain marker: not enough to assert rate
        // limiting
        assert!(network_failure_hint("StatusCode: 403").is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn start_stop_records_events_with_actor() {
        let engine = Engine::new(None);
        engine.add_project(cfg("p1", "sleep 30")).await.unwrap();
        engine.start("p1", Actor::Mcp).await.unwrap();
        let events = engine.recent_events("p1", 10);
        assert_eq!(events.last().unwrap().action, "start");
        assert_eq!(events.last().unwrap().actor, Actor::Mcp);

        engine.stop("p1", Actor::Gui).await.unwrap();
        let events = engine.recent_events("p1", 10);
        assert_eq!(events.last().unwrap().action, "stop");
        assert_eq!(events.last().unwrap().actor, Actor::Gui);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn restart_records_single_event() {
        let engine = Engine::new(None);
        engine.add_project(cfg("p2", "sleep 30")).await.unwrap();
        engine.start("p2", Actor::Gui).await.unwrap();
        wait_status(&engine, "p2", |s| s == ServiceStatus::Running).await;
        engine.restart("p2", Actor::Api).await.unwrap();
        wait_status(&engine, "p2", |s| s == ServiceStatus::Running).await;
        let events = engine.recent_events("p2", 10);
        let actions: Vec<&str> = events.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(actions, vec!["start", "restart"]);
        assert_eq!(events.last().unwrap().actor, Actor::Api);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_when_not_running_records_nothing() {
        let engine = Engine::new(None);
        engine.add_project(cfg("p3", "sleep 30")).await.unwrap();
        let _ = engine.stop("p3", Actor::Gui).await; // NotRunning: a no-op
        assert!(engine.recent_events("p3", 10).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn metrics_tick_fills_ring_and_tree() {
        let engine = Engine::new(None);
        engine.add_project(cfg("p4", "sleep 30")).await.unwrap();
        engine.start("p4", Actor::System).await.unwrap();
        wait_status(&engine, "p4", |s| s == ServiceStatus::Running).await;
        engine.metrics_tick();
        let detail = engine.live_detail("p4").unwrap();
        assert_eq!(detail.metrics.len(), 1);
        assert!(
            !detail.processes.is_empty(),
            "the process tree should contain at least the leader"
        );
        assert_eq!(detail.processes[0].depth, 0);

        // After stopping: the sample ring survives (diagnostic value),
        // the process tree clears per "returned only while running"
        engine.stop("p4", Actor::Gui).await.unwrap();
        let detail = engine.live_detail("p4").unwrap();
        assert_eq!(detail.metrics.len(), 1);
        assert!(detail.processes.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_tick_records_refused_connection() {
        let engine = Engine::new(None);
        let mut c = cfg("p5", "sleep 30");
        c.url = Some("http://127.0.0.1:9".into()); // discard port: always refused
        engine.add_project(c).await.unwrap();
        engine.start("p5", Actor::Gui).await.unwrap();
        wait_status(&engine, "p5", |s| s == ServiceStatus::Running).await;
        // no_proxy: the refused-connection semantics rely on "no one
        // listening on a local port"; developer shells often carry
        // http_proxy, and an environment proxy would turn the refusal
        // into a 502 response, flipping the status assertion
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        engine.probe_tick(Some(&http)).await;
        let detail = engine.live_detail("p5").unwrap();
        assert_eq!(detail.probes.len(), 1);
        assert!(!detail.probes[0].ok);
        assert!(detail.probes[0].status.is_none());
        assert!(detail.probes[0].latency_ms < 3000);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn natural_exit_and_spawn_fail_are_attributed() {
        let engine = Engine::new(None);
        let mut rx = engine.subscribe_events();

        // Natural exit: the waiter publishes Stopped, audit_state_change
        // records exit 0
        engine.add_project(cfg("p6", "true")).await.unwrap();
        engine.start("p6", Actor::Gui).await.unwrap();
        wait_status(&engine, "p6", |s| s == ServiceStatus::Stopped).await;
        let mut last: HashMap<String, ServiceStatus> = HashMap::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.project_id == "p6" {
                engine.audit_state_change(ev, &mut last);
            }
        }
        let events = engine.recent_events("p6", 10);
        let actions: Vec<&str> = events.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(actions, vec!["start", "exit"]);
        assert_eq!(events.last().unwrap().detail.as_deref(), Some("exit 0"));

        // Spawn failure: the start action carries its own failure
        // detail; crash is suppressed by fail_reason
        let mut bad = cfg("p7", "true");
        bad.path = "/nonexistent-dir".into();
        engine.add_project(bad).await.unwrap();
        assert!(engine.start("p7", Actor::Gui).await.is_err());
        let mut last: HashMap<String, ServiceStatus> = HashMap::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.project_id == "p7" {
                engine.audit_state_change(ev, &mut last);
            }
        }
        let events = engine.recent_events("p7", 10);
        let actions: Vec<&str> = events.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(actions, vec!["start"]);
        assert!(events[0].detail.is_some());
    }

    /// Action-output archive and streaming broadcast: a custom check
    /// command with multi-line output → the archive contains all the
    /// output, running lands false, subscribers receive begin/chunks/
    /// end in order
    #[tokio::test]
    async fn cli_action_log_records_and_broadcasts() {
        let engine = std::sync::Arc::new(Engine::new(None));
        let key = "demo:bin:t2:/bin2".to_string();
        let t = crate::cli::CliTool {
            key: key.clone(),
            name: "t2".into(),
            path: "/bin/t2".into(),
            source: crate::cli::CliSource::Standalone,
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
            attribution: crate::cli::Attribution::unknown(),
        };
        engine.cli.apply_scan(HashMap::from([(key.clone(), t)]));
        engine.cli_set_user(
            &key,
            crate::cli::CliUserPatch {
                check_cmd: Some("printf 'l1\nl2\n'".into()),
                ..Default::default()
            },
        );

        let mut rx = engine.subscribe_cli_logs();
        let out = engine
            .clone()
            .run_cli_user_command(&key, true)
            .await
            .unwrap();
        assert!(
            out.contains("l1"),
            "the command result still returns: {out}"
        );

        let log = engine
            .cli_action_log(&key)
            .expect("action-output archive present");
        assert_eq!(log.kind, "check");
        assert!(!log.running, "running=false after the end");
        assert_eq!(log.ok, Some(true), "success outcome archived");
        assert!(
            log.text.contains("l1") && log.text.contains("l2"),
            "archive contains all the output"
        );

        let (mut saw_begin, mut saw_chunk, mut saw_end) = (false, false, false);
        while let Ok(ev) = rx.try_recv() {
            if ev.key != key {
                continue;
            }
            if ev.running && ev.text.is_empty() {
                saw_begin = true;
            } else if ev.running {
                saw_chunk = true;
            } else {
                saw_end = true;
            }
        }
        assert!(saw_begin, "begin event (running=true, empty text)");
        assert!(saw_chunk, "output chunk event");
        assert!(saw_end, "end event (running=false)");

        // Failure branch: non-zero exit → ok=Some(false) (the basis for
        // the long-lived failure card)
        engine.cli_set_user(
            &key,
            crate::cli::CliUserPatch {
                check_cmd: Some("echo boom >&2; exit 3".into()),
                ..Default::default()
            },
        );
        let err = engine
            .clone()
            .run_cli_user_command(&key, true)
            .await
            .unwrap_err();
        assert_eq!(err.code, "command_exit_code", "actual: {err:?}");
        assert!(
            err.detail.contains("exit code 3"),
            "exit code enters the error detail: {err:?}"
        );
        let log = engine
            .cli_action_log(&key)
            .expect("failures are archived too");
        assert_eq!(log.ok, Some(false));
        assert!(!log.running);
        assert!(log.text.contains("boom"), "stderr output enters the tail");
    }

    #[tokio::test]
    async fn cli_user_command_check_drives_status_update_runs_and_rescans() {
        let engine = std::sync::Arc::new(Engine::new(None));
        let mut t = crate::cli::CliTool {
            key: "demo:t:tapd".into(),
            name: "tapd".into(),
            path: "/bin/tapd".into(),
            source: crate::cli::CliSource::Standalone,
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
            attribution: crate::cli::Attribution::unknown(),
        };
        t.key = "demo:bin:t:/bin".into();
        engine.cli.apply_scan(HashMap::from([(t.key.clone(), t)]));
        let key = "demo:bin:t:/bin";

        // Not configured → plain-language error
        let err = engine
            .clone()
            .run_cli_user_command(key, true)
            .await
            .unwrap_err();
        assert_eq!(err.code, "user_command_not_configured");

        // Configure the check command (outputs the latest version) →
        // latest written, status flips to update-available
        let dir = std::env::temp_dir().join(format!("nt-usercmd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        engine.cli_set_user(
            key,
            crate::cli::CliUserPatch {
                check_cmd: Some("echo 2.5.0".into()),
                ..Default::default()
            },
        );
        let res = engine
            .clone()
            .run_cli_user_command(key, true)
            .await
            .unwrap();
        assert_eq!(res, "2.5.0");
        let snap = engine.cli_snapshot();
        let e = snap.tools.iter().find(|e| e.tool.key == key).unwrap();
        assert_eq!(e.tool.latest.as_deref(), Some("2.5.0"));
        assert_eq!(e.status, Some(crate::cli::CliStatus::UpdateAvailable));

        // A command whose binary PATH cannot resolve is rejected before
        // anything runs: the missing name is the error (not "exit code
        // 127"), the output card records it, nothing stays registered
        engine.cli_set_user(
            key,
            crate::cli::CliUserPatch {
                update_cmd: Some("nt-no-such-bin-xyz upgrade --yes".into()),
                ..Default::default()
            },
        );
        let err = engine
            .clone()
            .run_cli_user_command(key, false)
            .await
            .unwrap_err();
        assert_eq!(err.code, "command_not_found");
        assert_eq!(err.detail, "nt-no-such-bin-xyz");
        let log = engine
            .cli_action_log(key)
            .expect("preflight failure is archived");
        assert!(!log.running && log.ok == Some(false) && log.text.contains("nt-no-such-bin-xyz"));
        assert!(!engine.cli_snapshot().running_actions.contains_key(key));

        // Upgrade command: executes successfully (side-effect evidence)
        // + triggers a rescan (the rescan clears real-machine scan
        // results beyond the demo; this tool isn't a demo key and will
        // be merged by the real-machine scan — only command execution
        // and absence of errors are asserted here)
        let marker = dir.join("updated.marker");
        engine.cli_set_user(
            key,
            crate::cli::CliUserPatch {
                update_cmd: Some(format!("touch {}", marker.display())),
                ..Default::default()
            },
        );
        engine
            .clone()
            .run_cli_user_command(key, false)
            .await
            .unwrap();
        assert!(marker.exists(), "the upgrade command actually ran");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The scanned binary exists but sits outside the app's PATH (a tool
    /// left in a previous node version's global bin after an nvm
    /// switch): the error names the location, so the user learns where
    /// it went instead of reading "command not found"
    #[tokio::test]
    async fn user_command_off_path_names_the_binary_location() {
        let dir = std::env::temp_dir().join(format!("nt-offpath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("nt-ghostcli");
        std::fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut p = std::fs::metadata(&bin).unwrap().permissions();
            p.set_mode(0o755);
            std::fs::set_permissions(&bin, p).unwrap();
        }
        let engine = std::sync::Arc::new(Engine::new(None));
        let t = crate::cli::CliTool {
            key: "bin:nt-ghostcli:nt-ghostcli".into(),
            name: "nt-ghostcli".into(),
            path: bin.to_string_lossy().to_string(),
            source: crate::cli::CliSource::Standalone,
            version: Some("1.0.0".into()),
            ..mk_min_cli_tool()
        };
        let key = t.key.clone();
        engine.cli.apply_scan(HashMap::from([(key.clone(), t)]));
        engine.cli_set_user(
            &key,
            crate::cli::CliUserPatch {
                update_cmd: Some("nt-ghostcli upgrade".into()),
                ..Default::default()
            },
        );
        let err = engine
            .clone()
            .run_cli_user_command(&key, false)
            .await
            .unwrap_err();
        assert_eq!(err.code, "command_off_path");
        assert_eq!(err.detail, format!("nt-ghostcli: {}", bin.display()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cli_action_rejects_unknown_key_and_packageless_tool() {
        let engine = std::sync::Arc::new(Engine::new(None));
        // Unknown identity key: no command executed, plain-language
        // error
        let err = engine
            .clone()
            .run_cli_action("nope", CliAction::Update)
            .await
            .unwrap_err();
        assert_eq!(err.code, "tool_not_found");
        // Agent report stub (source=unknown, no package name): no
        // package semantics, rejected
        engine.report_cli_install("foo", None, Some("0.1.0"), "T");
        let key = crate::cli::scan::stub_key("foo", None);
        let err = engine
            .clone()
            .run_cli_action(&key, CliAction::Uninstall)
            .await
            .unwrap_err();
        assert_eq!(err.code, "no_package_semantics", "actual: {err:?}");
    }

    /// The action surface of missing-state entries: cli_missing entries
    /// offer no Update/Uninstall — plain-language rejection without
    /// entering the machinery (no action registered, no subprocess
    /// spawned)
    #[tokio::test]
    async fn cli_action_rejects_missing_flagged_tool() {
        let engine = std::sync::Arc::new(Engine::new(None));
        let mut t = crate::cli::CliTool {
            key: "npm:@openai/codex:codex".into(),
            name: "codex".into(),
            path: "/nonexistent/noterm-missing-action".into(),
            source: crate::cli::CliSource::Npm,
            package: Some("@openai/codex".into()),
            cli_missing: true,
            ..mk_min_cli_tool()
        };
        t.key = "npm:@openai/codex:codex".into();
        let key = t.key.clone();
        engine.cli.apply_scan(HashMap::from([(key.clone(), t)]));

        for (action, code) in [
            (CliAction::Update, "missing_tool_update"),
            (CliAction::Uninstall, "missing_tool_uninstall"),
        ] {
            let err = engine
                .clone()
                .run_cli_action(&key, action)
                .await
                .unwrap_err();
            assert_eq!(err.code, code, "actual: {err:?}");
        }
        assert!(
            engine.cli_active_actions().is_empty(),
            "the rejection path must not register an action"
        );
    }

    /// Same-origin serial queue: two npm-family actions (Npm/Pnpm, same
    /// family) must serialize — no overlapping execution windows
    /// (start/end each land as adjacent pairs in the marker), and the
    /// queued action's begin log is emitted only after the first one's
    /// end (queuing emits no fake start)
    #[tokio::test]
    async fn cli_action_same_lane_serializes_execution() {
        let engine = std::sync::Arc::new(Engine::new(None));
        // Warm the PATH cache: the first shell probe takes up to 8s,
        // which must not count toward the timing assertions
        let _ = crate::shellenv::shell_path().await;
        let dir = std::env::temp_dir().join(format!("nt-lane-ser-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("marker");
        let m = marker.display().to_string();
        let cmd = |tag: &str| crate::cli::action::ActionCommand {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                format!("echo {tag}-start >> {m}; sleep 0.5; echo {tag}-end >> {m}"),
            ],
        };

        let mut rx = engine.subscribe_cli_logs();
        let (a_engine, b_engine) = (engine.clone(), engine.clone());
        let (cmd_a, cmd_b) = (cmd("A"), cmd("B"));
        let started = Instant::now();
        let (ra, rb) = tokio::join!(
            a_engine.run_queued_cli_action(
                crate::cli::CliSource::Npm,
                "npm:a",
                "update",
                &cmd_a,
                30
            ),
            b_engine.run_queued_cli_action(
                crate::cli::CliSource::Pnpm,
                "pnpm:b",
                "update",
                &cmd_b,
                30
            ),
        );
        let elapsed = started.elapsed();
        assert!(ra.1.is_ok(), "A executed successfully: {:?}", ra.1);
        assert!(rb.1.is_ok(), "B executed successfully: {:?}", rb.1);
        // Serial lower bound: two 0.5s actions total ≥ 1s (with 50ms of
        // scheduling headroom)
        assert!(
            elapsed >= Duration::from_millis(950),
            "same-family actions must serialize: {elapsed:?}"
        );
        let order: Vec<String> = std::fs::read_to_string(&marker)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert!(
            order == vec!["A-start", "A-end", "B-start", "B-end"]
                || order == vec!["B-start", "B-end", "A-start", "A-end"],
            "no overlapping execution windows (start/end adjacent pairs): {order:?}"
        );

        // begin events are emitted only at actual start: the later
        // runner's begin must come after the earlier runner's end
        // (chunk events have running=true but carry text — filtered
        // out)
        let mut seq: Vec<(String, &str)> = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.key != "npm:a" && ev.key != "pnpm:b" {
                continue;
            }
            if !ev.running {
                seq.push((ev.key.clone(), "end"));
            } else if ev.text.is_empty() {
                seq.push((ev.key.clone(), "begin"));
            }
        }
        assert_eq!(seq.len(), 4, "each action gets one begin/end pair: {seq:?}");
        let first = seq[0].0.as_str();
        let second = if first == "npm:a" { "pnpm:b" } else { "npm:a" };
        assert_eq!(
            seq,
            vec![
                (first.to_string(), "begin"),
                (first.to_string(), "end"),
                (second.to_string(), "begin"),
                (second.to_string(), "end"),
            ],
            "the queued action's begin comes after the earlier one's end: {seq:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Same-origin serial queue: npm and brew share no directory
    /// family — the two actions must run in parallel. Measured against
    /// a single action instead of a fixed wall clock: every action pays
    /// the uncached proxy-resolution shell dump before its command runs,
    /// and that latency depends on the machine's interactive shell
    #[tokio::test]
    async fn cli_action_cross_lane_runs_in_parallel() {
        let engine = std::sync::Arc::new(Engine::new(None));
        // Warm the PATH cache: the first shell probe takes up to 8s,
        // which must not count toward the timing assertions
        let _ = crate::shellenv::shell_path().await;
        let cmd = crate::cli::action::ActionCommand {
            program: "/bin/sleep".into(),
            args: vec!["0.8".into()],
        };
        // Baseline: one action on its own (shell dump + command)
        let single_started = Instant::now();
        let (_, base_result) = engine
            .run_queued_cli_action(crate::cli::CliSource::Npm, "npm:base", "update", &cmd, 30)
            .await;
        assert!(base_result.is_ok());
        let single = single_started.elapsed();

        let (a_engine, b_engine) = (engine.clone(), engine.clone());
        let started = Instant::now();
        let (ra, rb) = tokio::join!(
            a_engine.run_queued_cli_action(crate::cli::CliSource::Npm, "npm:a", "update", &cmd, 30),
            b_engine.run_queued_cli_action(
                crate::cli::CliSource::Homebrew,
                "brew:b",
                "update",
                &cmd,
                30
            ),
        );
        let elapsed = started.elapsed();
        assert!(ra.1.is_ok() && rb.1.is_ok());
        // Parallel costs about one action's time; wrongly serialized it
        // would add the second command's full 0.8s on top of the baseline
        assert!(
            elapsed < single + Duration::from_millis(500),
            "cross-family actions must not block each other (one action {single:?}, two in parallel {elapsed:?})"
        );
    }

    /// Same-origin serial queue: a prior action's non-zero exit doesn't
    /// clog the queue — the slot releases as usual and the queued
    /// action executes as usual, successfully
    #[tokio::test]
    async fn cli_action_failure_does_not_block_queue() {
        let engine = std::sync::Arc::new(Engine::new(None));
        let _ = crate::shellenv::shell_path().await;
        let fail_cmd = crate::cli::action::ActionCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "sleep 0.6; exit 3".into()],
        };
        let ok_cmd = crate::cli::action::ActionCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "sleep 0.3; echo done".into()],
        };
        let (a_engine, b_engine) = (engine.clone(), engine.clone());
        let started = Instant::now();
        let (ra, rb) = tokio::join!(
            a_engine.run_queued_cli_action(
                crate::cli::CliSource::Npm,
                "npm:a",
                "update",
                &fail_cmd,
                30
            ),
            b_engine.run_queued_cli_action(
                crate::cli::CliSource::Bun,
                "bun:b",
                "update",
                &ok_cmd,
                30
            ),
        );
        let elapsed = started.elapsed();
        let err = ra.1.expect_err("A should fail");
        assert_eq!(err.code, "command_exit_code", "actual: {err:?}");
        assert!(
            err.detail.contains("exit code 3"),
            "exit code enters the error detail: {err:?}"
        );
        assert!(
            rb.1.is_ok(),
            "B runs as usual after A's failure: {:?}",
            rb.1
        );
        // B queues for A's slot (A holds it 0.6s) then runs 0.3s; without
        // queuing it would wrap up in ≈ 0.6s
        assert!(
            elapsed >= Duration::from_millis(750),
            "failure releases the slot; the queued follower executes: {elapsed:?}"
        );
        // Outcomes archived separately: A's failure stays, B succeeds
        assert_eq!(engine.cli_action_log("npm:a").unwrap().ok, Some(false));
        assert_eq!(engine.cli_action_log("bun:b").unwrap().ok, Some(true));
    }

    /// Same-origin serial queue: a queued action still counts as "in
    /// flight" — while a same-family predecessor holds the lane, an
    /// action registered (run_cli_action's request-time registration
    /// semantics) and queued has its entry kept by the concurrent
    /// rescan's vanish protection; once the queue drains and the
    /// registration clears (run_cli_action's wrap-up timing), the next
    /// round cleans up as usual
    #[tokio::test]
    async fn queued_action_is_kept_by_scan_disappear_guard() {
        let engine = std::sync::Arc::new(Engine::new(None));
        let _ = crate::shellenv::shell_path().await;
        // Two npm-family entries, neither path on disk (the reify-gap
        // shape — only the "action in flight" defense can save them)
        engine.cli.apply_scan(HashMap::from([
            (
                "npm:@a:a".to_string(),
                mk_remove_tool(
                    "npm:@a:a",
                    crate::cli::CliSource::Npm,
                    Some("a"),
                    "/nonexistent/nt-lane-a",
                ),
            ),
            (
                "npm:@b:b".to_string(),
                mk_remove_tool(
                    "npm:@b:b",
                    crate::cli::CliSource::Npm,
                    Some("b"),
                    "/nonexistent/nt-lane-b",
                ),
            ),
        ]));
        // Request-time registration (same timing as run_cli_action:
        // register first, then queue)
        assert!(
            engine
                .cli
                .active_actions
                .insert_if_absent("npm:@a:a", CliAction::Update)
        );
        assert!(
            engine
                .cli
                .active_actions
                .insert_if_absent("npm:@b:b", CliAction::Update)
        );
        let hold_cmd = crate::cli::action::ActionCommand {
            program: "/bin/sleep".into(),
            args: vec!["0.5".into()],
        };
        let quick_cmd = crate::cli::action::ActionCommand {
            program: "/usr/bin/true".into(),
            args: vec![],
        };
        // A holds the npm lane; B (pnpm, same family) waits in queue
        let a_task = {
            let engine = engine.clone();
            tokio::spawn(async move {
                engine
                    .run_queued_cli_action(
                        crate::cli::CliSource::Npm,
                        "npm:@a:a",
                        "update",
                        &hold_cmd,
                        30,
                    )
                    .await
            })
        };
        let b_task = {
            let engine = engine.clone();
            tokio::spawn(async move {
                engine
                    .run_queued_cli_action(
                        crate::cli::CliSource::Pnpm,
                        "npm:@b:b",
                        "update",
                        &quick_cmd,
                        30,
                    )
                    .await
            })
        };
        // With A holding the lane and B hanging on the queue, an empty
        // scan arrives (entry paths all off disk)
        tokio::time::sleep(Duration::from_millis(200)).await;
        engine.cli.apply_scan(HashMap::new());
        let snap = engine.cli_snapshot();
        let keys: Vec<&str> = snap.tools.iter().map(|e| e.tool.key.as_str()).collect();
        assert!(
            keys.contains(&"npm:@b:b"),
            "the queued entry is kept by vanish protection: {keys:?}"
        );
        assert!(
            keys.contains(&"npm:@a:a"),
            "the executing entry is equally protected: {keys:?}"
        );

        // Queue drained + registrations cleared (run_cli_action's
        // wrap-up timing) → the next round cleans up as usual
        let (ra, rb) = (a_task.await.unwrap(), b_task.await.unwrap());
        assert!(
            ra.1.is_ok() && rb.1.is_ok(),
            "A/B should both succeed: A={:?} B={:?}",
            ra.1,
            rb.1
        );
        engine.cli.active_actions.remove("npm:@a:a");
        engine.cli.active_actions.remove("npm:@b:b");
        engine.cli.apply_scan(HashMap::new());
        assert!(
            engine.cli_snapshot().tools.is_empty(),
            "action over and path off disk → cleanup as usual"
        );
    }

    /// Standalone-tool removal eligibility gate — pure logic, touching
    /// no osascript/Finder, runnable in any environment: a package name
    /// (belongs to package-manager uninstall), other sources (each has
    /// its owner), or no path (the pending-stub shape) are all rejected
    /// in plain language with the file untouched. Pure-function tests
    /// for command construction/rejection shapes and the eligibility
    /// matrix live in action.rs (trash_command_* / removable_*).
    #[tokio::test]
    async fn cli_remove_rejects_guard_violations() {
        let dir = std::env::temp_dir().join(format!("nt-remove-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("fakebin");
        std::fs::write(&bin, "#!/bin/sh\necho fake\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut p = std::fs::metadata(&bin).unwrap().permissions();
            p.set_mode(0o755);
            std::fs::set_permissions(&bin, p).unwrap();
        }

        let engine = std::sync::Arc::new(Engine::new(None));
        let bin_path = bin.display().to_string();
        let guards = HashMap::from([
            // A package name (the package-manager-fallback shape) →
            // reject and point to uninstall
            (
                "g1".to_string(),
                mk_remove_tool(
                    "g1",
                    crate::cli::CliSource::Standalone,
                    Some("pkg"),
                    &bin_path,
                ),
            ),
            // Other sources each have their owner → reject
            (
                "g2".to_string(),
                mk_remove_tool("g2", crate::cli::CliSource::Homebrew, None, &bin_path),
            ),
            // No path (the pending-stub shape) → reject
            (
                "g3".to_string(),
                mk_remove_tool("g3", crate::cli::CliSource::Standalone, None, ""),
            ),
        ]);
        engine.cli.apply_scan(guards);

        let err = engine
            .clone()
            .run_cli_action("g1", CliAction::Remove)
            .await
            .unwrap_err();
        assert_eq!(
            err.code, "remove_not_allowed",
            "entries with a package name should be guided to uninstall: {err:?}"
        );
        let err = engine
            .clone()
            .run_cli_action("g2", CliAction::Remove)
            .await
            .unwrap_err();
        assert_eq!(
            err.code, "remove_not_allowed",
            "brew tools aren't deletable: {err:?}"
        );
        let err = engine
            .clone()
            .run_cli_action("g3", CliAction::Remove)
            .await
            .unwrap_err();
        assert_eq!(err.code, "remove_no_path", "no path rejected: {err:?}");
        assert!(
            bin.exists(),
            "the file must remain untouched on the rejection path"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Standalone-tool removal success path + failure archive: runs the
    /// real Finder Trash (osascript asks Finder to move the file into
    /// the Trash, recoverable) — requires an **interactive GUI
    /// session**. GitHub macOS runners' step processes live outside the
    /// Aqua session, where `tell application "Finder"` hangs until
    /// timeout (actions/runner-images#553 and #7531 on record) — the
    /// root cause of CI going red.
    /// The gate uses an explicit opt-in environment variable rather
    /// than probing for an Aqua session: the available probes
    /// (osascript/AppleScript itself, launchctl queries) are precisely
    /// the unreliable channel in headless environments, and a
    /// misjudgment would only add new flakiness; the env is
    /// deterministic — locally, run with `NOTERM_TEST_FINDER=1` (e.g.
    /// `NOTERM_TEST_FINDER=1 cargo test -p noterm-engine cli_remove`);
    /// CI simply doesn't set it and the test skips with a printed
    /// reason. The Finder-independent eligibility/shape-matrix tests
    /// run always (the gate test above + action.rs pure functions).
    #[tokio::test]
    async fn cli_remove_trashes_via_finder_end_to_end() {
        if std::env::var("NOTERM_TEST_FINDER").is_err() {
            eprintln!(
                "skipped: NOTERM_TEST_FINDER not set (running Finder trash removal requires an \
                 interactive GUI session; headless CI steps outside Aqua hang — \
                 actions/runner-images#7531). Run locally with: \
                 NOTERM_TEST_FINDER=1 cargo test -p noterm-engine cli_remove"
            );
            return;
        }
        let dir = std::env::temp_dir().join(format!("nt-remove-finder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("fakebin");
        std::fs::write(&bin, "#!/bin/sh\necho fake\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut p = std::fs::metadata(&bin).unwrap().permissions();
            p.set_mode(0o755);
            std::fs::set_permissions(&bin, p).unwrap();
        }

        let engine = std::sync::Arc::new(Engine::new(None));
        let bin_path = bin.display().to_string();
        // A legal target: standalone, no package name, absolute path
        engine.cli.apply_scan(HashMap::from([(
            "ok1".to_string(),
            mk_remove_tool("ok1", crate::cli::CliSource::Standalone, None, &bin_path),
        )]));

        // Write the manual-layer config first: it must survive removal
        // (the config is still there on reinstall)
        engine.cli_set_user(
            "ok1",
            crate::cli::CliUserPatch {
                note: Some("survives removal".into()),
                ..Default::default()
            },
        );

        let mut rx = engine.subscribe_cli_logs();
        engine
            .clone()
            .run_cli_action("ok1", CliAction::Remove)
            .await
            .expect("legal target removal succeeds");
        // The file left its original location (Finder moved it to the
        // Trash — really run; not moving means red)
        assert!(
            !bin.exists(),
            "the binary should have been moved to the Trash"
        );
        // Immediate manifest removal (not waiting for the rescan)
        assert!(
            !engine
                .cli_snapshot()
                .tools
                .iter()
                .any(|e| e.tool.key == "ok1"),
            "the entry is removed along with the deletion"
        );
        // Action archive: kind=remove's begin/end broadcast as a pair;
        // on the success path the entry and the archive are cleared
        // together (an in-memory record shouldn't outlive the tool —
        // the failure card stays only on failure, see the failure
        // branch below)
        let mut saw_begin = false;
        let mut saw_end = false;
        while let Ok(ev) = rx.try_recv() {
            if ev.key == "ok1" && ev.kind == "remove" {
                if ev.running && ev.text.is_empty() {
                    saw_begin = true;
                }
                if !ev.running {
                    saw_end = true;
                }
            }
        }
        assert!(
            saw_begin && saw_end,
            "the remove action broadcasts begin/end"
        );
        assert!(
            engine.cli_action_log("ok1").is_none(),
            "after success the archive goes with the entry (failure-card semantics stay only on failure)"
        );

        // Failure branch: a legal path but a nonexistent file →
        // osascript exits non-zero → plain-language error, the failure
        // archive stays (kind=remove, ok=false), entry and file both
        // untouched
        engine.cli.apply_scan(HashMap::from([(
            "bad1".to_string(),
            mk_remove_tool(
                "bad1",
                crate::cli::CliSource::Standalone,
                None,
                "/nonexistent/fakebin",
            ),
        )]));
        let err = engine
            .clone()
            .run_cli_action("bad1", CliAction::Remove)
            .await
            .unwrap_err();
        assert_eq!(
            err.code, "trash_failed",
            "failure reported in plain language: {err:?}"
        );
        let log = engine
            .cli_action_log("bad1")
            .expect("failure archive persists");
        assert_eq!(log.kind, "remove");
        assert_eq!(log.ok, Some(false));
        assert!(
            engine
                .cli_snapshot()
                .tools
                .iter()
                .any(|e| e.tool.key == "bad1"),
            "the entry stays put on the failure path"
        );

        // Manual layer preserved: after a rescan (the removal wrap-up
        // already ran) the same-key entry is replanted, the note intact
        engine.cli.apply_scan(HashMap::from([(
            "ok1".to_string(),
            mk_remove_tool("ok1", crate::cli::CliSource::Standalone, None, &bin_path),
        )]));
        let snap = engine.cli_snapshot();
        let e = snap.tools.iter().find(|e| e.tool.key == "ok1").unwrap();
        assert_eq!(
            e.note.as_deref(),
            Some("survives removal"),
            "the manual layer survives deletion"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Entry base for the removal tests (mk_remove_tool): the CliTool
    /// construction shared by both removal tests
    fn mk_remove_tool(
        key: &str,
        source: crate::cli::CliSource,
        package: Option<&str>,
        path: &str,
    ) -> crate::cli::CliTool {
        crate::cli::CliTool {
            key: key.into(),
            name: "fakebin".into(),
            path: path.into(),
            source,
            package: package.map(str::to_string),
            version: Some("1.0.0".into()),
            ..mk_min_cli_tool()
        }
    }

    /// CliTool test base: the all-empty default shape (individual tests
    /// override fields as needed)
    fn mk_min_cli_tool() -> crate::cli::CliTool {
        crate::cli::CliTool {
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

    /// Immediate version backfill after an upgrade (real dws feedback):
    /// when the binary has been rewritten by the upgrade command,
    /// refresh_cli_version_now probes just this one bin and flips the
    /// status from "update available" to "up to date" in place —
    /// without waiting out the multi-second full rescan
    #[tokio::test]
    async fn refresh_cli_version_now_flips_status_without_full_scan() {
        let dir = std::env::temp_dir().join(format!("nt-refresh-ver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("fakew");
        std::fs::write(
            &bin,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ] || [ \"$1\" = \"-V\" ]; then echo \"fakew version 2.0.0\"; exit 0; fi\nexit 0\n",
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut p = std::fs::metadata(&bin).unwrap().permissions();
            p.set_mode(0o755);
            std::fs::set_permissions(&bin, p).unwrap();
        }

        let engine = Engine::new(None);
        let mut t = crate::cli::CliTool {
            key: "bin:fakew:fakew".into(),
            name: "fakew".into(),
            path: bin.to_string_lossy().to_string(),
            source: crate::cli::CliSource::Standalone,
            package: None,
            bins: None,
            version: Some("1.0.0".into()),
            latest: Some("2.0.0".into()),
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
        };
        t.key = "demo:bin:fakew:x".into();
        let key = t.key.clone();
        engine.seed_cli_tool(t);
        let snap = engine.cli_snapshot();
        assert_eq!(
            snap.tools[0].status,
            Some(crate::cli::CliStatus::UpdateAvailable)
        );

        engine.refresh_cli_version_now(&key, "/usr/bin:/bin").await;
        let snap = engine.cli_snapshot();
        assert_eq!(snap.tools[0].tool.version.as_deref(), Some("2.0.0"));
        assert_eq!(snap.tools[0].status, Some(crate::cli::CliStatus::UpToDate));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seed_cli_demo_covers_sources_statuses_and_multibin() {
        use crate::cli::AgentConfidence;
        let engine = Engine::new(None);
        engine.seed_cli_demo();
        let snap = engine.cli_snapshot();
        assert_eq!(
            snap.tools.len(),
            8,
            "the eight-piece set: gh/claude/ffmpeg/rg/dws + codex + kimi/dsh"
        );
        let statuses: Vec<_> = snap.tools.iter().map(|e| e.status).collect();
        assert!(statuses.contains(&Some(crate::cli::CliStatus::UpdateAvailable)));
        assert!(statuses.contains(&Some(crate::cli::CliStatus::UpToDate)));
        assert!(statuses.contains(&Some(crate::cli::CliStatus::NotChecked)));
        // Multi-bin package aggregation shape (command-card data
        // source)
        let ffmpeg = snap.tools.iter().find(|e| e.tool.name == "ffmpeg").unwrap();
        assert!(ffmpeg.tool.bins.as_deref().is_some_and(|b| b.len() == 3));
        // All entries held under demo: keys (the apply_scan retention
        // basis)
        assert!(snap.tools.iter().all(|e| e.tool.key.starts_with("demo:")));

        // Agents-domain demo shapes: four list hits
        // (claude/codex/kimi/dsh) — dependency sniffing has been
        // deleted; identification has no third shape anymore
        let agents: Vec<_> = snap
            .tools
            .iter()
            .filter(|e| e.tool.agent_confidence.is_some())
            .collect();
        assert_eq!(agents.len(), 4);
        let by_name = |n: &str| snap.tools.iter().find(|e| e.tool.name == n).unwrap();
        assert_eq!(
            by_name("claude").tool.agent_confidence,
            Some(AgentConfidence::Known)
        );
        assert_eq!(
            by_name("codex").tool.agent_confidence,
            Some(AgentConfidence::Known)
        );
        // Agent metadata demo: codex carries login state + the MCP
        // mount list (including the noterm bootstrap shape — the data
        // source of the frontend's "integrated with NoTerm" badge)
        let codex = by_name("codex");
        assert_eq!(codex.tool.login_state, Some(true));
        assert_eq!(
            codex.tool.mcp_servers,
            Some(vec![
                "noterm".to_string(),
                "exa".to_string(),
                "playwright".to_string()
            ])
        );
        // Extended list shapes: kimi via the scoped package name
        // (@moonshot-ai/kimi-code), dsh via the bare bin (Standalone
        // without a package name)
        let kimi = by_name("kimi");
        assert_eq!(kimi.tool.agent_confidence, Some(AgentConfidence::Known));
        assert_eq!(kimi.tool.package.as_deref(), Some("@moonshot-ai/kimi-code"));
        let dsh = by_name("dsh");
        assert_eq!(dsh.tool.agent_confidence, Some(AgentConfidence::Known));
        assert_eq!(dsh.tool.package, None);
        // Reverse-index data in place: gh attributed to Claude Code,
        // dws to Codex (the report-name cross-match presented by the
        // frontend's query side); dws carries standalone-install file
        // size and an unsigned verdict
        assert_eq!(
            by_name("gh").tool.attribution.agent.as_deref(),
            Some("Claude Code")
        );
        let dws = by_name("dws");
        assert_eq!(dws.tool.attribution.agent.as_deref(), Some("Codex"));
        assert_eq!(
            dws.tool.attribution.kind,
            crate::cli::AttributionKind::Agent
        );
        assert_eq!(dws.tool.file_size, Some(18_874_368));
        assert_eq!(dws.tool.code_signed, Some(false));
        // Registry metadata demo (detail description row/license row)
        assert!(by_name("gh").tool.description.is_some());
        assert_eq!(by_name("gh").tool.license.as_deref(), Some("MIT"));
    }

    /// Startup purge: an env-less session must be able to clear demo
    /// entries baked into the archive by an env-carrying session; with
    /// the env present, seeding behaves as before (the assertions
    /// above double as the regression lock)
    #[test]
    fn purge_cli_demo_clears_seed_entries_idempotently() {
        let engine = Engine::new(None);
        engine.seed_cli_demo();
        assert_eq!(engine.cli_snapshot().tools.len(), 8);
        assert!(engine.purge_cli_demo());
        assert!(
            engine.cli_snapshot().tools.is_empty(),
            "no demo entries left in the manifest after the purge"
        );
        // Idempotent: a repeated purge has nothing to clear (returns
        // false)
        assert!(!engine.purge_cli_demo());
        assert!(engine.cli_snapshot().tools.is_empty());
    }
}
