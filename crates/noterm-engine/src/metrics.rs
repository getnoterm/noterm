//! Data layer for the detail page's "live health check": resource sampling,
//! access probes, and activity (audit) events.
//!
//! All three share the same pipeline philosophy as logs: the engine owns the
//! ring buffers as the source of truth and the view is just a renderer —
//! opening a page backfills the full history, and switching tabs or going
//! back never loses the curves.

use serde::{Deserialize, Serialize};

/// Resource sample ring capacity: one frame per 3s × 100 ≈ nearly 5 minutes
/// of curve
pub const METRICS_RING_CAP: usize = 100;
/// Probe ring capacity: roughly one per 10s × 12 ≈ nearly 2 minutes of strips
pub const PROBE_RING_CAP: usize = 12;
/// In-memory ring cap for per-project activity events
pub const EVENTS_RING_CAP: usize = 200;
/// Cap on process rows shown in the resource tree (truncated during worker
/// storms, keeps the panel from growing unbounded)
pub const PROC_ROWS_CAP: usize = 32;

/// One resource sample frame (process-tree totals; CPU is the sum of
/// single-core percentages, can exceed 100)
#[derive(Debug, Clone, Copy, Serialize)]
pub struct MetricsSample {
    pub ts_ms: u64,
    pub cpu_percent: f32,
    pub mem_bytes: u64,
}

/// One row of the process tree (depth drives the frontend's indented tree)
#[derive(Debug, Clone, Serialize)]
pub struct ProcRow {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub mem_bytes: u64,
    /// Tree depth: 0 for the leader, 1 for direct children, ...
    pub depth: u32,
}

/// One access-entry probe result
#[derive(Debug, Clone, Serialize)]
pub struct ProbeRecord {
    pub ts_ms: u64,
    /// HTTP-level success (a status code came back and the request itself
    /// didn't error); 4xx/5xx still count as reached — "connects but
    /// returns 500" and "connection refused" are two very different signals
    /// when debugging
    pub ok: bool,
    pub status: Option<u16>,
    pub latency_ms: u32,
    /// Network-layer failure reason (connection refused / timeout / DNS
    /// etc.); None when ok=true
    pub error: Option<String>,
}

/// Operator attribution: GUI / local HTTP API / MCP / engine-autonomous
/// behavior
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Gui,
    Api,
    Mcp,
    System,
}

/// One activity event (a timeline merging audit and state changes).
/// The global event file stores one per line (including project_id);
/// per-project queries return them as-is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub ts_ms: u64,
    pub project_id: String,
    pub actor: Actor,
    /// Action kind: start / stop / restart / crash / exit / learn_url / adopt
    pub action: String,
    /// Extra detail (exit code, port, failure reason, etc.), shown after the
    /// action name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One live-health backfill for the detail page: full history on open, no
/// warm-up needed
#[derive(Debug, Clone, Serialize)]
pub struct LiveDetail {
    pub metrics: Vec<MetricsSample>,
    /// Process tree from the latest sample (non-empty only while running)
    pub processes: Vec<ProcRow>,
    pub probes: Vec<ProbeRecord>,
    pub events: Vec<AuditEvent>,
}

/// Walk the process tree by pgid from the sysinfo process table: totals +
/// depth-tagged rows (BFS order). Build the parent → children index once,
/// then traverse: for services with many workers (webpack etc.), a linear
/// full-table scan per node would be O(n²), and the 3s sampling tick
/// amplifies that badly.
pub(crate) fn sample_tree(
    procs: &sysinfo::System,
    leader: sysinfo::Pid,
) -> Option<(crate::types::ResourceStats, Vec<ProcRow>)> {
    use std::collections::{HashMap, VecDeque};

    if !procs.processes().contains_key(&leader) {
        return None; // leader has exited: nothing to report
    }
    let mut by_parent: HashMap<sysinfo::Pid, Vec<sysinfo::Pid>> = HashMap::new();
    for (pid, pr) in procs.processes() {
        if let Some(parent) = pr.parent() {
            by_parent.entry(parent).or_default().push(*pid);
        }
    }
    let mut cpu = 0f32;
    let mut mem = 0u64;
    let mut rows = Vec::new();
    // BFS: row order = tree order (leader first, children expanded by
    // depth); the frontend indents by depth
    let mut queue = VecDeque::new();
    queue.push_back((leader, 0u32));
    let mut seen = std::collections::HashSet::new();
    while let Some((pid, depth)) = queue.pop_front() {
        if !seen.insert(pid) {
            continue;
        }
        let Some(p) = procs.processes().get(&pid) else {
            continue;
        };
        cpu += p.cpu_usage();
        mem += p.memory();
        if rows.len() < PROC_ROWS_CAP {
            rows.push(ProcRow {
                pid: pid.as_u32(),
                name: p.name().to_string_lossy().to_string(),
                cpu_percent: p.cpu_usage(),
                mem_bytes: p.memory(),
                depth,
            });
        }
        if let Some(children) = by_parent.get(&pid) {
            for c in children {
                queue.push_back((*c, depth + 1));
            }
        }
    }
    Some((
        crate::types::ResourceStats {
            cpu_percent: cpu,
            mem_bytes: mem,
        },
        rows,
    ))
}

/// Activity-event persistence: global JSONL append + compact-to-half +
/// startup backfill. Event volume is tiny (a few per minute), so the append
/// handle is not kept open; IO failures degrade silently — persistence must
/// never affect the main process-management flow (same principle as log
/// persistence)
pub struct EventLog {
    path: std::path::PathBuf,
    lock: std::sync::Mutex<()>,
}

/// Event file cap: exceeded → compact to half (keep the newest lines)
const EVENT_LIMIT_BYTES: u64 = 256 * 1024;

impl EventLog {
    pub fn new(path: std::path::PathBuf) -> Self {
        Self {
            path,
            lock: std::sync::Mutex::new(()),
        }
    }

    pub fn append(&self, ev: &AuditEvent) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(meta) = std::fs::metadata(&self.path)
            && meta.len() > EVENT_LIMIT_BYTES
        {
            Self::compact(&self.path);
        }
        let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return;
        };
        let Ok(line) = serde_json::to_string(ev) else {
            return;
        };
        use std::io::Write;
        let _ = writeln!(f, "{line}");
    }

    pub fn load_into(&self, out: &mut std::collections::VecDeque<AuditEvent>, cap: usize) {
        let Ok(content) = std::fs::read_to_string(&self.path) else {
            return;
        };
        for line in content.lines() {
            match serde_json::from_str::<AuditEvent>(line) {
                Ok(ev) => {
                    if out.len() == cap {
                        out.pop_front();
                    }
                    out.push_back(ev);
                }
                Err(_) => continue, // silently skip lines from manual edits / format changes
            }
        }
    }

    /// Compact to half: keep the second (newest) half of the file's lines
    fn compact(path: &std::path::Path) {
        let Ok(content) = std::fs::read_to_string(path) else {
            return;
        };
        let lines: Vec<&str> = content.lines().collect();
        let keep_from = lines.len() - lines.len() / 2;
        let kept = lines[keep_from..].join("\n") + "\n";
        let tmp = path.with_extension("jsonl.tmp");
        if std::fs::write(&tmp, kept).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_event_serializes_actor_snake_case() {
        let ev = AuditEvent {
            ts_ms: 1,
            project_id: "p".into(),
            actor: Actor::Mcp,
            action: "restart".into(),
            detail: None,
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains("\"actor\":\"mcp\""));
        assert!(!json.contains("detail"), "None detail must not serialize");
    }

    #[test]
    fn event_log_append_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("noterm-events-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.jsonl");
        let log = EventLog::new(path.clone());
        for i in 0..3 {
            log.append(&AuditEvent {
                ts_ms: 1000 + i,
                project_id: "p1".into(),
                actor: Actor::Gui,
                action: "start".into(),
                detail: (i == 1).then(|| "exit 1".to_string()),
            });
        }
        log.append(&AuditEvent {
            ts_ms: 2000,
            project_id: "p2".into(),
            actor: Actor::System,
            action: "crash".into(),
            detail: None,
        });
        let mut out = std::collections::VecDeque::new();
        log.load_into(&mut out, EVENTS_RING_CAP);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].project_id, "p1");
        assert_eq!(out[1].detail.as_deref(), Some("exit 1"));
        assert_eq!(out[3].actor, Actor::System);
        // Capacity truncation: keep only the newest
        let mut capped = std::collections::VecDeque::new();
        log.load_into(&mut capped, 2);
        assert_eq!(capped.len(), 2);
        assert_eq!(capped[0].ts_ms, 1002);
        assert_eq!(capped[1].ts_ms, 2000);
        // Bad lines skipped
        std::fs::write(&path, "not-json\n").unwrap();
        let mut fresh = std::collections::VecDeque::new();
        log.load_into(&mut fresh, 10);
        assert!(fresh.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
