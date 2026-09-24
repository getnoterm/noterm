//! 详情页「实时体检」数据层：资源采样、访问探活、动态（审计）事件。
//!
//! 三类数据共用同一条管线哲学（与日志一致）：引擎持有环形缓冲为主，
//! 视图只是渲染器——打开即回填完整历史，切页签/返回不丢曲线。

use serde::{Deserialize, Serialize};

/// 资源采样环容量：3s 一帧 × 100 ≈ 近 5 分钟曲线
pub const METRICS_RING_CAP: usize = 100;
/// 探活环容量：约 10s 一次 × 12 ≈ 近 2 分钟条带
pub const PROBE_RING_CAP: usize = 12;
/// 每项目动态事件在内存环的上限
pub const EVENTS_RING_CAP: usize = 200;
/// 资源树展示的进程数上限（worker 风暴时截断，防面板无限长）
pub const PROC_ROWS_CAP: usize = 32;

/// 一帧资源采样（进程树合计；CPU 为单核百分比之和，可 >100）
#[derive(Debug, Clone, Copy, Serialize)]
pub struct MetricsSample {
    pub ts_ms: u64,
    pub cpu_percent: f32,
    pub mem_bytes: u64,
}

/// 进程树的一行（深度用于前端缩进画树）
#[derive(Debug, Clone, Serialize)]
pub struct ProcRow {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub mem_bytes: u64,
    /// 树深度：领头进程 0，直接子进程 1……
    pub depth: u32,
}

/// 一次访问入口探测结果
#[derive(Debug, Clone, Serialize)]
pub struct ProbeRecord {
    pub ts_ms: u64,
    /// HTTP 语义成功（拿到状态码且请求未出错）；4xx/5xx 也算拿到——
    /// 「能连上但 500」与「连接被拒」对排查是两种完全不同的信号
    pub ok: bool,
    pub status: Option<u16>,
    pub latency_ms: u32,
    /// 网络层失败原因（连接被拒 / 超时 / DNS 等）；ok=true 时为 None
    pub error: Option<String>,
}

/// 操作者归因：GUI / 本地 HTTP API / MCP / 引擎自主行为
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Gui,
    Api,
    Mcp,
    System,
}

/// 一条动态事件（审计 + 状态合并的时间线）。
/// 全局事件文件按行存储（含 project_id）；单项目查询原样返回。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub ts_ms: u64,
    pub project_id: String,
    pub actor: Actor,
    /// 动作种别：start / stop / restart / crash / exit / learn_url / adopt
    pub action: String,
    /// 补充细节（exit code、端口、失败原因等），展示在动作名之后
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// 详情页实时体检的一次回填：打开即有完整历史，无需热身
#[derive(Debug, Clone, Serialize)]
pub struct LiveDetail {
    pub metrics: Vec<MetricsSample>,
    /// 最近一次采样的进程树（仅运行中非空）
    pub processes: Vec<ProcRow>,
    pub probes: Vec<ProbeRecord>,
    pub events: Vec<AuditEvent>,
}

/// 从 sysinfo 进程表按 pgid 遍历进程树：合计 + 带深度的行（BFS 序）。
/// 一次建 parent → children 索引再遍历：worker 多的服务（webpack 等）
/// 若逐节点线性扫全表是 O(n²)，采样 tick 每 3s 一次放大明显。
pub(crate) fn sample_tree(
    procs: &sysinfo::System,
    leader: sysinfo::Pid,
) -> Option<(crate::types::ResourceStats, Vec<ProcRow>)> {
    use std::collections::{HashMap, VecDeque};

    if !procs.processes().contains_key(&leader) {
        return None; // 领头进程已退出：无占用可报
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
    // BFS：行序 = 树序（领头在前、子进程按深度展开），前端按 depth 缩进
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

/// 动态事件持久化：全局 JSONL 追加写 + 截半压实 + 启动回填。
/// 事件量极小（每分钟几条），追加句柄不常驻；IO 失败静默降级，
/// 持久化永远不影响进程管理主链路（与日志持久化同一原则）
pub struct EventLog {
    path: std::path::PathBuf,
    lock: std::sync::Mutex<()>,
}

/// 事件文件上限：超出即截半压实（保留最新的行）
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
                Err(_) => continue, // 手工编辑/格式变更的行静默跳过
            }
        }
    }

    /// 截半压实：保留文件后半（最新的）行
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
        assert!(!json.contains("detail"), "None detail 不应序列化");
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
        // 容量截断：只留最新
        let mut capped = std::collections::VecDeque::new();
        log.load_into(&mut capped, 2);
        assert_eq!(capped.len(), 2);
        assert_eq!(capped[0].ts_ms, 1002);
        assert_eq!(capped[1].ts_ms, 2000);
        // 坏行跳过
        std::fs::write(&path, "not-json\n").unwrap();
        let mut fresh = std::collections::VecDeque::new();
        log.load_into(&mut fresh, 10);
        assert!(fresh.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
