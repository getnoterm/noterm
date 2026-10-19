//! Single-service lifecycle management: spawn, log piping, graceful
//! shutdown, process-group kill.
//!
//! Darwin specifics: the child runs in its own group via `process_group(0)`
//! (pgid == child pid); stopping signals the whole group so shell-wrapped
//! call trees like `npm run dev` exit entirely, leaving no orphans.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, watch};

use crate::error::{EngineError, EngineResult};
use crate::logfile::LogPersistor;
use crate::ring::RingBuffer;
use crate::types::{
    ConfigEvent, LogEvent, LogLine, LogStream, ProjectConfig, RestartPolicy, ServiceEvent,
    ServiceState, ServiceStatus, now_ms,
};
use crate::url_detect;

/// Default graceful-stop window: after SIGTERM, wait this long before
/// escalating to SIGKILL
pub const DEFAULT_STOP_GRACE_MS: u64 = 4000;

/// Backoff delay before auto-restart: leaves a window for "user manually
/// stops / edits" and keeps crash storms from spinning at full speed
pub const DEFAULT_RESTART_DELAY_MS: u64 = 1000;

/// "Fast crash" threshold by lifetime: exits shorter than this window count
/// against the crash budget; once the budget is spent, restarts stop
pub const FAST_CRASH_WINDOW_MS: u64 = 5000;

/// Consecutive-fast-crash budget: after this many "dies right after
/// starting" runs, auto-restart gives up (prevents infinite crash loops)
pub const MAX_FAST_RESTARTS: u32 = 5;

/// Delay for the listen-port probe fallback: wait this long after entering
/// Running before scanning listening ports (gives the service time to
/// start)
pub const LISTEN_PROBE_DELAY_MS: u64 = 3000;

/// Shared control block for one service
pub struct Managed {
    pub config: StdMutex<ProjectConfig>,
    /// Mutual-exclusion window for lifecycle ops like start / stop,
    /// preventing concurrent operations from interleaving
    pub op: tokio::sync::Mutex<()>,
    /// Live process-group id (== leader child pid); None means no running
    /// child
    pub running_pg: Arc<StdMutex<Option<u32>>>,
    /// stop() requested flag; the waiter uses it to classify a clean exit
    /// as Stopped rather than Error
    pub stop_req: Arc<AtomicBool>,
    /// Generation counter of manual start/stop; a pending auto-restart
    /// belongs only to the generation that created it.
    pub control_epoch: AtomicU64,
    /// An entry was learned from logs during this run; the port probe
    /// should keep that address.
    log_url_seen: AtomicBool,
    /// Latest state value
    pub state_tx: Arc<watch::Sender<ServiceState>>,
    /// Authoritative reader end of the state.
    ///
    /// Must be kept alive: once every receiver of a tokio watch drops,
    /// `send` no longer stores new values — losing the initial receiver
    /// would freeze snapshots at the initial state forever.
    pub state_rx: StdMutex<watch::Receiver<ServiceState>>,
    /// Per-service event sequence, monotonically increasing, used by the
    /// frontend to drop out-of-order events
    pub seq: Arc<AtomicU64>,
    /// Output ring buffer
    pub ring: Arc<RingBuffer>,
    /// Log line sequence (fed from an engine-level shared counter): tail
    /// replay and live events carry the same seq, letting the frontend
    /// deduplicate the overlap between startup backfill and the live
    /// stream (same idea as the state-event seq)
    pub log_seq: Arc<AtomicU64>,
    /// Log persistence (None when logs_dir is not configured: memory ring
    /// only)
    pub logs: Option<Arc<LogPersistor>>,
    /// Config-change broadcast (currently emitted only when an access
    /// entry is auto-detected); injected by the Engine at creation
    pub config_events_tx: broadcast::Sender<ConfigEvent>,
    /// Auto-restart backoff delay (injected by the Engine; tests shorten
    /// it to speed up cases)
    pub restart_delay_ms: AtomicU64,
    /// Consecutive-fast-crash counter: reset by exits with uptime >=
    /// FAST_CRASH_WINDOW_MS and by manual stops
    pub restart_streak: AtomicU32,
    /// Project removed from the registry: pending auto-restart tasks give
    /// up on it, preventing deleted projects from coming back to life
    pub detached: AtomicBool,
    /// Process was adopted as a startup survivor (no waiter supervising
    /// it): stop_service publishes the terminal state itself
    pub adopted: AtomicBool,
}

impl Managed {
    pub fn new(
        config: ProjectConfig,
        config_events_tx: broadcast::Sender<ConfigEvent>,
        log_seq: Arc<AtomicU64>,
        logs: Option<Arc<LogPersistor>>,
    ) -> Self {
        let (state_tx, state_rx) = watch::channel(ServiceState::initial());
        Self {
            config: StdMutex::new(config),
            op: tokio::sync::Mutex::new(()),
            running_pg: Arc::new(StdMutex::new(None)),
            stop_req: Arc::new(AtomicBool::new(false)),
            control_epoch: AtomicU64::new(0),
            log_url_seen: AtomicBool::new(false),
            state_tx: Arc::new(state_tx),
            state_rx: StdMutex::new(state_rx),
            seq: Arc::new(AtomicU64::new(0)),
            ring: Arc::new(RingBuffer::default()),
            log_seq,
            logs,
            config_events_tx,
            restart_delay_ms: AtomicU64::new(DEFAULT_RESTART_DELAY_MS),
            restart_streak: AtomicU32::new(0),
            detached: AtomicBool::new(false),
            adopted: AtomicBool::new(false),
        }
    }

    /// Called when the project is removed from the Engine registry: blocks
    /// in-flight auto-restart tasks from reviving it
    pub fn detach(&self) {
        self.detached.store(true, Ordering::SeqCst);
    }

    pub fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn current_state(&self) -> ServiceState {
        self.state_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .borrow()
            .clone()
    }

    /// Update the state snapshot and return the value with the new seq
    /// (broadcasting is the caller's job). started_at converges here: a
    /// timestamp on entering Running, cleared in every other state.
    pub fn build_state(
        &self,
        status: ServiceStatus,
        pid: Option<u32>,
        exit_code: Option<i32>,
        message: Option<String>,
        fail_reason: Option<crate::types::FailReason>,
    ) -> ServiceState {
        ServiceState {
            status,
            pid,
            exit_code,
            message,
            fail_reason,
            started_at_ms: if status == ServiceStatus::Running {
                Some(now_ms())
            } else {
                None
            },
            seq: self.next_seq(),
        }
    }
}

/// Send a signal to the process group; `sig == 0` doubles as a liveness
/// probe
fn signal_pg(pgid: u32, sig: i32) -> bool {
    // SAFETY: only calls libc killpg with valid integer handles
    let rc = unsafe { libc::killpg(pgid as libc::pid_t, sig) };
    if rc == 0 {
        return true;
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        false // process group gone: all members dead
    } else {
        true // permission or other errors: conservatively treat as alive
    }
}

/// Process-group liveness probe (shared by adoption-hint checks and the
/// watchdog)
pub(crate) fn group_alive(pgid: u32) -> bool {
    signal_pg(pgid, 0)
}

/// Write one output line into the memory ring and the log file, and push
/// it to the global log broadcast
pub(crate) fn record_line(
    managed: &Managed,
    logs_tx: &broadcast::Sender<LogEvent>,
    stream: LogStream,
    text: String,
) {
    let project_id = managed
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .id
        .clone();
    let line = LogLine {
        ts_ms: now_ms(),
        seq: managed.log_seq.fetch_add(1, Ordering::SeqCst) + 1,
        stream,
        text,
    };
    managed.ring.push(line.clone());
    if let Some(persistor) = &managed.logs {
        persistor.append(&line);
    }
    let _ = logs_tx.send(LogEvent { project_id, line });
}

/// Learn the access entry from one output line (Phase 3): only updates
/// when unset or previously auto-detected; a user-entered URL is never
/// overwritten ("once filled, remembered"). The learned result is
/// broadcast via ConfigEvent; persistence is lazy — written by the next
/// persist() during a config operation, and even if lost to a crash it is
/// re-learned at the next start.
fn maybe_learn_url(managed: &Arc<Managed>, pgid: u32, text: &str) {
    let Some(url) = url_detect::extract_local_url(text) else {
        return;
    };
    let project_id = {
        let mut cfg = managed.config.lock().unwrap_or_else(|e| e.into_inner());
        if *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner()) != Some(pgid) {
            return;
        }
        // Headless service (No UI): no access-entry learning — the "Open"
        // semantics are entirely absent
        if cfg.no_ui {
            return;
        }
        managed.log_url_seen.store(true, Ordering::SeqCst);
        if cfg.url.as_deref() == Some(url.as_str()) {
            return;
        }
        if cfg.url.is_some() && !cfg.url_auto {
            return; // manual wins
        }
        cfg.url = Some(url.clone());
        cfg.url_auto = true;
        cfg.id.clone()
    };
    let _ = managed.config_events_tx.send(ConfigEvent {
        project_id,
        url: Some(url),
    });
}

/// Listen-port probe fallback: for "silent services" that print no address
/// (databases etc.), scan the process group's TCP listening ports once
/// after entering Running and backfill the access entry as "auto". Shares
/// the same semantics as log learning: manual entries are never
/// overwritten.
async fn learn_listen_url(managed: &Arc<Managed>, pgid: u32) {
    let project_id = {
        let cfg = managed.config.lock().unwrap_or_else(|e| e.into_inner());
        let can_learn = !cfg.no_ui && (cfg.url.is_none() || cfg.url_auto);
        if !can_learn {
            return;
        }
        cfg.id.clone()
    };
    if managed.current_state().status != ServiceStatus::Running {
        return;
    }
    if *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner()) != Some(pgid) {
        return;
    }
    let Some(port) = detect_listen_port(pgid).await else {
        return;
    };
    let url = format!("http://localhost:{port}");
    let changed = {
        let mut cfg = managed.config.lock().unwrap_or_else(|e| e.into_inner());
        if *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner()) != Some(pgid)
            || managed.log_url_seen.load(Ordering::SeqCst)
            || cfg.url.as_deref() == Some(url.as_str())
            || (cfg.url.is_some() && !cfg.url_auto)
        {
            false
        } else {
            cfg.url = Some(url.clone());
            cfg.url_auto = true;
            true
        }
    };
    if changed {
        let _ = managed.config_events_tx.send(ConfigEvent {
            project_id,
            url: Some(url),
        });
    }
}

/// Scan the process group's TCP LISTEN ports; with multiple ports, take
/// the smallest (stable and predictable).
async fn detect_listen_port(pgid: u32) -> Option<u16> {
    let out = tokio::process::Command::new(lsof_path())
        .args([
            "-a",
            "-nP",
            &format!("-g{pgid}"),
            "-iTCP",
            "-sTCP:LISTEN",
            "-F",
            "n",
        ])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ports: Vec<u16> = text
        .lines()
        .filter_map(|l| l.strip_prefix('n'))
        .filter_map(|addr| addr.rsplit(':').next()?.parse::<u16>().ok())
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports.into_iter().next()
}

/// Strip ANSI escape sequences (CSI / OSC / two-byte escapes).
/// Subprocesses often emit colored logs (tracing etc.): a terminal can
/// interpret them, a log panel would only show garbage; stripping at the
/// pipe entrance also makes URL detection more robust on colored output.
/// Trailing whitespace is cleaned up too.
fn strip_ansi(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                // CSI: ESC [ parameter/intermediate bytes, terminated by
                // 0x40–0x7E (e.g. the color SGR "m")
                chars.next();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC: ESC ] ... terminated by BEL or ESC \ (window
                // titles etc.)
                chars.next();
                loop {
                    match chars.next() {
                        None | Some('\x07') => break,
                        Some('\x1b') => {
                            chars.next();
                            break;
                        }
                        Some(_) => {}
                    }
                }
            }
            _ => {
                // Other two-byte escapes: ESC + one character
                chars.next();
            }
        }
    }
    out.trim_end().to_string()
}

/// Per-line read cap: when a service emits an unbounded run without
/// newlines (progress-bar spam, binary garbage), an in-flight line buffer
/// would grow unbounded and eat memory; past the cap the line is truncated
/// with a marker and the remaining bytes continue on the next "line"
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Read one output stream in a loop, recording line by line.
/// Not BufReader::lines(): it returns InvalidData on invalid UTF-8, and
/// treating Err as EOF would silence the stream forever — a service
/// printing latin-1/binary garbage triggers exactly that. read_until works
/// at the byte level and lossy decoding keeps the log stream flowing.
async fn pipe_stream(
    managed: Arc<Managed>,
    pgid: u32,
    stream_label: LogStream,
    stream: impl tokio::io::AsyncRead + Unpin,
    logs_tx: broadcast::Sender<LogEvent>,
) {
    let mut reader = BufReader::new(stream);
    let mut buf: Vec<u8> = Vec::with_capacity(512);
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) => break, // EOF
            Ok(_) => {}
            Err(e) => {
                // Pipe errors (EPIPE etc.) treated as end of stream;
                // retries on interruption. Invalid UTF-8 never lands here
                // (read_until is byte-level)
                if e.kind() != std::io::ErrorKind::Interrupted {
                    break;
                }
                continue;
            }
        }
        let truncated = buf.len() > MAX_LINE_BYTES;
        if truncated {
            buf.truncate(MAX_LINE_BYTES);
        }
        let mut text = String::from_utf8_lossy(&buf).trim_end().to_string();
        if truncated {
            text.push_str(" …(truncated)");
        }
        let text = strip_ansi(&text);
        record_line(&managed, &logs_tx, stream_label, text.clone());
        maybe_learn_url(&managed, pgid, &text);
    }
}

/// The user's login shell. The GUI process has a very narrow PATH; the
/// authoritative PATH is captured by the shellenv module and injected at
/// spawn time — here we only pick the right shell binary.
fn login_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string())
}

/// Narrow GUI PATH: prefer the absolute /usr/sbin/lsof (shared by adoption
/// checks and the port probe)
pub(crate) fn lsof_path() -> &'static str {
    if std::path::Path::new("/usr/sbin/lsof").exists() {
        "/usr/sbin/lsof"
    } else {
        "lsof"
    }
}

/// Common exit point for state transitions: updates the watch and
/// broadcasts the event
pub(crate) fn publish(
    events_tx: &broadcast::Sender<ServiceEvent>,
    managed: &Arc<Managed>,
    state: ServiceState,
) {
    let _ = managed.state_tx.send(state.clone());
    let _ = events_tx.send(ServiceEvent {
        project_id: managed
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .id
            .clone(),
        state,
    });
}

/// Full flow to start a service. The caller must already hold the
/// `managed.op` lock.
///
/// On success two tasks are spawned internally:
/// - stdout / stderr pipe tasks (line parsing → ring buffer + log
///   broadcast)
/// - a waiter task: waits for the child to exit, cleans up the pgid and
///   publishes the terminal state
pub async fn start_service(
    events_tx: &broadcast::Sender<ServiceEvent>,
    logs_tx: &broadcast::Sender<LogEvent>,
    managed: &Arc<Managed>,
) -> EngineResult<ServiceState> {
    let cfg = managed
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let cur = managed.current_state();
    match cur.status {
        ServiceStatus::Running => return Err(EngineError::AlreadyRunning),
        ServiceStatus::Starting => return Err(EngineError::Starting),
        ServiceStatus::Stopped | ServiceStatus::Error => {}
    }

    if managed.detached.load(Ordering::SeqCst) {
        return Err(EngineError::NotFound(cfg.id));
    }
    let epoch = managed.control_epoch.fetch_add(1, Ordering::SeqCst) + 1;

    // A new spawn returns to waiter supervision: the adopted flag only
    // holds while the survivor process is alive
    managed.adopted.store(false, Ordering::SeqCst);
    m_stop_req_reset(managed);
    publish(
        events_tx,
        managed,
        managed.build_state(
            ServiceStatus::Starting,
            None,
            None,
            Some(cfg.command.clone()),
            None,
        ),
    );

    let (mut child, running_state) = match launch_session(events_tx, logs_tx, managed).await {
        Ok(pair) => pair,
        Err(e) => return Err(e),
    };
    let state_snapshot = running_state.clone();
    let mut started_at_ms = running_state.started_at_ms;

    // Session supervisor task: owns the child exclusively until exit;
    // pgid cleanup, terminal-state publishing and auto-restart all
    // converge here. Auto-restart loops back through launch_session after
    // a backoff, inside this task, without re-entering start_service.
    let pg_slot = managed.running_pg.clone();
    let stop_req = managed.stop_req.clone();
    let events = events_tx.clone();
    let logs = logs_tx.clone();
    let mgmt = managed.clone();
    tokio::spawn(async move {
        loop {
            let exit = child.wait().await;
            // macOS: processes killed by a signal expose no exit code
            // (WIFSIGNALED ⇒ code()=None)
            let code = exit.ok().and_then(|s| s.code());
            let exited_pgid = *pg_slot.lock().unwrap_or_else(|e| e.into_inner());
            // After the leader exits, the whole group must still be
            // reaped; the terminal state and pgid update together once the
            // group is gone. Its grace window is handled here too;
            // natural exits also go TERM → KILL.
            if let Some(pgid) = exited_pgid {
                terminate_group(pgid, Duration::from_millis(DEFAULT_STOP_GRACE_MS)).await;
                while group_alive(pgid) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            pg_slot.lock().unwrap_or_else(|e| e.into_inner()).take();

            // User-initiated stop ⇒ Stopped (exit code not shown, avoiding
            // a misleading "exit -1"), and the crash budget is refunded:
            // the next manual start begins from zero
            if stop_req.load(Ordering::SeqCst) {
                mgmt.restart_streak.store(0, Ordering::SeqCst);
                publish(
                    &events,
                    &mgmt,
                    mgmt.build_state(ServiceStatus::Stopped, None, None, None, None),
                );
                return;
            }

            let status = if code.unwrap_or(-1) == 0 {
                ServiceStatus::Stopped
            } else {
                ServiceStatus::Error
            };
            // Attribution emits only the code (FailReason); message is
            // demoted to pure technical detail (exit code) — the frontend
            // renders copy per code, the engine produces no UI language
            let base = (status == ServiceStatus::Error).then(|| {
                let fail = humanize_exit_reason(&mgmt.ring.last_n(40))
                    .unwrap_or(crate::types::FailReason::UnexpectedExit);
                (
                    Some(format!("exit code {}", code.unwrap_or(-1))),
                    Some(fail),
                )
            });

            // Crash budget: an exit with a long enough uptime
            // (>= FAST_CRASH_WINDOW_MS) resets the counter to start fresh
            let uptime_ms = now_ms().saturating_sub(started_at_ms.unwrap_or(0));
            if uptime_ms >= FAST_CRASH_WINDOW_MS {
                mgmt.restart_streak.store(0, Ordering::SeqCst);
            }
            let streak = mgmt.restart_streak.fetch_add(1, Ordering::SeqCst) + 1;

            // Restart eligibility: OnFailure only rescues unexpected
            // crashes; Always relaunches even clean exits (scripts that
            // finish and keep going)
            let policy = mgmt
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .restart;
            let eligible = match policy {
                RestartPolicy::Never => false,
                RestartPolicy::OnFailure => status == ServiceStatus::Error,
                RestartPolicy::Always => true,
            };
            let gave_up = eligible && streak > MAX_FAST_RESTARTS;

            let (message, fail_reason) = if gave_up {
                (
                    Some(format!("exit code {}", code.unwrap_or(-1))),
                    Some(if status == ServiceStatus::Error {
                        crate::types::FailReason::CrashLoop { attempts: streak }
                    } else {
                        crate::types::FailReason::RepeatedExit
                    }),
                )
            } else {
                base.unwrap_or((None, None))
            };
            publish(
                &events,
                &mgmt,
                mgmt.build_state(status, None, code, message, fail_reason),
            );

            if !eligible || gave_up {
                return;
            }

            // Relaunch after backoff; the user may have manually
            // started/stopped/removed in the meantime — yield to each
            let delay = mgmt.restart_delay_ms.load(Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if mgmt.detached.load(Ordering::SeqCst) {
                return; // project deleted, do not revive
            }
            let _g = mgmt.op.lock().await;
            if mgmt.detached.load(Ordering::SeqCst)
                || mgmt.control_epoch.load(Ordering::SeqCst) != epoch
            {
                return;
            }
            if !matches!(
                mgmt.current_state().status,
                ServiceStatus::Stopped | ServiceStatus::Error
            ) {
                return; // terminal state changed by a user action; hand
                // back control
            }
            match launch_session(&events, &logs, &mgmt).await {
                Ok((next_child, st)) => {
                    child = next_child;
                    started_at_ms = st.started_at_ms;
                }
                // Spawn failure is a deterministic error: launch_session
                // has already published Error; no retry
                Err(_) => return,
            }
        }
    });

    Ok(state_snapshot)
}

/// One session: spawn the child, take over the output pipes, publish the
/// Running state and return the child. Spawn failure is a deterministic
/// error — publish Error and return it as-is; the caller does not
/// auto-retry. The caller must already hold the `managed.op` lock (the
/// auto-restart path also calls under the lock).
async fn launch_session(
    events_tx: &broadcast::Sender<ServiceEvent>,
    logs_tx: &broadcast::Sender<LogEvent>,
    managed: &Arc<Managed>,
) -> EngineResult<(tokio::process::Child, ServiceState)> {
    let cfg = managed
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let mut cmd = Command::new(login_shell());
    cmd.args(["-l", "-c", &cfg.command])
        .current_dir(&cfg.path)
        // A double-clicked GUI inherits launchd's narrow PATH: explicitly
        // inject the user shell's authoritative PATH (see shellenv) so
        // npm/cargo etc. behave like in a terminal; the project's own PATH
        // is appended after and can override the injected value
        .env("PATH", crate::shellenv::shell_path().await);
    // "Pass proxy to services" (Settings → Network): a login shell only
    // picks up .zprofile-level rc, so proxy injection in .zshrc
    // (Stargate-style) never reaches the service process — when the toggle
    // is on, complete the proxy set (bypass list included); the service's
    // own env comes after and can override
    if crate::proxy::current_config().pass_to_services {
        for (k, v) in crate::proxy::child_env_vars().await {
            cmd.env(k, v);
        }
    }
    cmd.envs(&cfg.env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0);

    let mut child = cmd.spawn().map_err(|e| {
        // The status side emits only the code + raw technical text (card
        // copy is rendered by the frontend per FailReason); the timeline's
        // start-action detail comes from EngineError::Spawn's Display
        // (prefix + raw OS error), the product's human-facing wording is
        // independent of UI language
        let st = managed.build_state(
            ServiceStatus::Error,
            None,
            None,
            Some(e.to_string()),
            Some(crate::types::FailReason::from_io(&e)),
        );
        publish(events_tx, managed, st);
        EngineError::Spawn(e.to_string())
    })?;

    let pid = child
        .id()
        .ok_or_else(|| EngineError::Spawn("no pid obtained for spawned process".into()))?;
    {
        // Shares the config lock with log learning so late log lines from
        // an old session cannot modify the new session's detection flags.
        let _config_guard = managed.config.lock().unwrap_or_else(|e| e.into_inner());
        *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner()) = Some(pid);
        managed.log_url_seen.store(false, Ordering::SeqCst);
    }

    // Take over both output pipes (stdout/stderr both feed access-entry
    // detection: Uvicorn and friends print their address on stderr)
    if let Some(out) = child.stdout.take() {
        tokio::spawn(pipe_stream(
            Arc::clone(managed),
            pid,
            LogStream::Out,
            out,
            logs_tx.clone(),
        ));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(pipe_stream(
            Arc::clone(managed),
            pid,
            LogStream::Err,
            err,
            logs_tx.clone(),
        ));
    }

    record_line(
        managed,
        logs_tx,
        LogStream::Out,
        format!("$ {}", cfg.command),
    );

    let running_state = managed.build_state(ServiceStatus::Running, Some(pid), None, None, None);
    publish(events_tx, managed, running_state.clone());

    // Listen-port probe fallback: one delayed scan so silent services get
    // their access entry seen too
    let probe_managed = Arc::clone(managed);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(LISTEN_PROBE_DELAY_MS)).await;
        learn_listen_url(&probe_managed, pid).await;
    });

    Ok((child, running_state))
}

fn m_stop_req_reset(managed: &Arc<Managed>) {
    managed.stop_req.store(false, Ordering::SeqCst);
}

/// Full flow to stop a service. The caller must already hold the
/// `managed.op` lock.
///
/// SIGTERM → poll within the grace window → SIGKILL if still alive.
/// For regular processes the terminal-state event is published by the
/// waiter task; this function only waits for it to settle. Adopted
/// survivors have no waiter, so this function publishes the terminal
/// state itself once the group is gone.
pub async fn stop_service(
    events_tx: &broadcast::Sender<ServiceEvent>,
    managed: &Arc<Managed>,
    grace: Duration,
) -> EngineResult<ServiceState> {
    managed.control_epoch.fetch_add(1, Ordering::SeqCst);
    let cur = managed.current_state();
    match cur.status {
        ServiceStatus::Stopped => return Err(EngineError::NotRunning),
        ServiceStatus::Error => return Err(EngineError::NotRunning),
        ServiceStatus::Starting => return Err(EngineError::Starting),
        ServiceStatus::Running => {}
    }

    managed.stop_req.store(true, Ordering::SeqCst);
    // The pgid may already be cleared by the waiter; keep waiting for its
    // terminal-state publication so a stopped state is returned.
    let pgid = *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pgid) = pgid
        && !terminate_group(pgid, grace).await
    {
        // Keep the pgid and running state, allowing the caller to stop
        // again.
        if managed.adopted.load(Ordering::SeqCst) {
            m_stop_req_reset(managed);
        }
        return Err(EngineError::Spawn(
            "stop timed out without confirmation; process still running".into(),
        ));
    }

    // Adopted processes have no waiter; the stop operation publishes the
    // terminal state.
    if managed.adopted.load(Ordering::SeqCst) {
        managed
            .running_pg
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        m_stop_req_reset(managed);
        publish(
            events_tx,
            managed,
            managed.build_state(ServiceStatus::Stopped, None, None, None, None),
        );
        return Ok(managed.current_state());
    }

    // Terminal state comes from the waiter; give it some time to land
    // (including the post-KILL cleanup)
    let mut rx = managed.state_tx.subscribe();
    let final_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let st = rx.borrow().clone();
        if !matches!(st.status, ServiceStatus::Running | ServiceStatus::Starting)
            && st.seq > cur.seq
        {
            return Ok(st);
        }
        if Instant::now() >= final_deadline {
            // Extreme fallback: even a stuck waiter must not hang stop
            // forever. The state is not confirmed settled here, so Running
            // must not be falsely reported as a successful stop — the
            // caller (Agent/frontend) needs to know the stop is
            // unconfirmed
            return Err(EngineError::Spawn(
                "stop timed out without confirmation; process still running".to_string(),
            ));
        }
        tokio::time::timeout(Duration::from_millis(50), rx.changed())
            .await
            .ok();
    }
}

/// Fully confirm the process group has stopped; after the leader exits,
/// keep waiting for the remaining members.
async fn terminate_group(pgid: u32, grace: Duration) -> bool {
    signal_pg(pgid, libc::SIGTERM);
    let deadline = Instant::now() + grace;
    while group_alive(pgid) {
        if Instant::now() >= deadline {
            signal_pg(pgid, libc::SIGKILL);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let confirm_deadline = Instant::now() + Duration::from_secs(2);
    while group_alive(pgid) {
        if Instant::now() >= confirm_deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    true
}

/// Signal-level fast stop (app-quit path): SIGTERM → short grace → SIGKILL,
/// only signals the process group — no waiting for state publication, no
/// touching the op lock. The caller exits the process right after; there
/// is no observer left for the terminal state — stop_service's full
/// semantics (up to 5s of terminal-state confirmation) once dragged Cmd+Q
/// into ~9s of unresponsiveness.
pub(crate) async fn halt_service(m: &Managed, grace: Duration) {
    m.control_epoch.fetch_add(1, Ordering::SeqCst);
    let Some(pgid) = *m.running_pg.lock().unwrap_or_else(|e| e.into_inner()) else {
        return;
    };
    m.stop_req.store(true, Ordering::SeqCst); // a late waiter classifies as Stopped via this
    signal_pg(pgid, libc::SIGTERM);
    let deadline = Instant::now() + grace;
    while signal_pg(pgid, 0) {
        if Instant::now() >= deadline {
            signal_pg(pgid, libc::SIGKILL);
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Human-readable attribution for common startup failures: scans the tail
/// of the pre-exit output and returns a structured attribution code
/// ([`crate::types::FailReason`]) on a known-pattern hit. Only confident
/// inferences (same principle as the human-friendly status); a miss
/// returns None and the caller falls back to UnexpectedExit. The engine
/// emits no copy — copy is rendered by frontend i18n per UI language.
fn humanize_exit_reason(lines: &[crate::types::LogLine]) -> Option<crate::types::FailReason> {
    use crate::types::FailReason;
    const PATTERNS: &[(&str, FailReason)] = &[
        ("eaddrinuse", FailReason::PortInUse),
        ("address already in use", FailReason::PortInUse),
        ("cannot find module", FailReason::MissingDependency),
        ("command not found", FailReason::CommandNotFound),
        ("no such file or directory", FailReason::PathNotFound),
        ("enoent", FailReason::PathNotFound),
        ("permission denied", FailReason::PermissionDenied),
        ("eacces", FailReason::PermissionDenied),
    ];
    for line in lines.iter().rev() {
        let lower = line.text.to_lowercase();
        for (pat, reason) in PATTERNS {
            if lower.contains(pat) {
                return Some(reason.clone());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::strip_ansi;

    #[test]
    fn strips_sgr_colors_but_keeps_text() {
        let raw = "\u{1b}[2m2026-08-30T10:42:36Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mtailr\u{1b}[0m: listening on 0.0.0.0:7700";
        assert_eq!(
            strip_ansi(raw),
            "2026-08-30T10:42:36Z  INFO tailr: listening on 0.0.0.0:7700"
        );
    }

    #[test]
    fn strips_osc_cursor_and_cleanes_trailing() {
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}hello"), "hello");
        assert_eq!(strip_ansi("\u{1b}[2J\u{1b}[Hcleared"), "cleared");
        assert_eq!(strip_ansi("plain log line"), "plain log line");
        assert_eq!(strip_ansi("trailing spaces   "), "trailing spaces");
    }

    mod humanize {
        use super::super::humanize_exit_reason;
        use crate::types::{FailReason, LogLine, LogStream};

        fn line(text: &str) -> LogLine {
            LogLine {
                ts_ms: 0,
                seq: 0,
                stream: LogStream::Err,
                text: text.into(),
            }
        }

        #[test]
        fn maps_known_failure_patterns() {
            let lines = vec![line(
                "Error: listen EADDRINUSE: address already in use :7700",
            )];
            assert_eq!(humanize_exit_reason(&lines), Some(FailReason::PortInUse));
            let lines = vec![line("/bin/sh: npm: command not found")];
            assert_eq!(
                humanize_exit_reason(&lines),
                Some(FailReason::CommandNotFound)
            );
            let lines = vec![line("Error: Cannot find module 'express'")];
            assert_eq!(
                humanize_exit_reason(&lines),
                Some(FailReason::MissingDependency)
            );
        }

        #[test]
        fn newest_line_wins_and_unknown_returns_none() {
            // An early line mentions enoent, but the newest line is
            // EADDRINUSE: newest wins
            let lines = vec![
                line("warning: open config: No such file or directory"),
                line("panic: bind EADDRINUSE 0.0.0.0:8080"),
            ];
            assert_eq!(humanize_exit_reason(&lines), Some(FailReason::PortInUse));
            assert_eq!(humanize_exit_reason(&[line("clean shutdown log")]), None);
            assert_eq!(humanize_exit_reason(&[]), None);
        }

        #[test]
        fn io_errors_fall_to_spawn_failed() {
            use std::io::ErrorKind;
            assert_eq!(
                FailReason::from_io(&std::io::Error::from(ErrorKind::NotFound)),
                FailReason::SpawnFailed
            );
            assert_eq!(
                FailReason::from_io(&std::io::Error::from(ErrorKind::Other)),
                FailReason::SpawnFailed
            );
        }
    }
}
