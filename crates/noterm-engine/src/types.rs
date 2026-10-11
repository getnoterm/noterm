//! 公共数据类型：项目配置、服务状态、日志行、事件

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// 服务运行状态（与前端 STATUS_LABELS 对齐，serde snake_case）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    /// 正在启动
    Starting,
    /// 正常运行
    Running,
    /// 已停止（含正常退出）
    Stopped,
    /// 出错 / 打不开了
    Error,
}

impl ServiceStatus {
    /// 人话状态文案（简易模式展示，见产品文档 4.2：不暴露 running/pid 等原始状态）
    pub fn human_label(self) -> &'static str {
        match self {
            Self::Starting => "正在启动",
            Self::Running => "正常运行",
            Self::Stopped => "已停止",
            Self::Error => "无法启动",
        }
    }
}

/// 崩溃自动重启策略（产品文档 模块 C：可配置策略）。
/// 默认不重启——兼容既有持久化文件，用户显式开启后才改变行为。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartPolicy {
    /// 任何非人为退出后都拉起（含正常退出 code 0）
    Always,
    /// 仅意外崩溃（非 0 退出 / 异常终止）后拉起
    OnFailure,
    /// 从不自动重启
    #[default]
    Never,
}

/// 项目配置：一个待管理的本地服务。
///
/// 产品不变量：`command` 是"给机器看的启动方式"，`url` 是"给人看的访问入口"，
/// 两字段独立建模、互不推导（产品文档 4.1）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// 新建时由调用方留空、引擎自动生成；`serde(default)` 保证前端表单可不带 id
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// 备注（可选）：人话用途说明，显示在卡片与列表副行（如"tailr 后端服务"）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 工作目录
    pub path: String,
    /// 启动命令（shell 模式执行，如 `npm run dev`）
    pub command: String,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    /// 访问入口（手动填写；Phase 3 起支持自动识别回填）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// true 表示 url 由引擎从日志自动识别（每次启动跟踪最新值）；
    /// 用户手动填写后为 false，永不被自动识别覆盖（"填过即记住"）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub url_auto: bool,
    /// 无界面服务（数据库 / 后台任务）：不学习、不探测访问入口，UI 不出
    /// 「打开」——启动与访问解耦的第三档（原型 open_with = No UI）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_ui: bool,
    /// 崩溃自动重启策略；默认不重启
    #[serde(default)]
    pub restart: RestartPolicy,
    /// 分组标签（P1 项目分组；前端按逗号分隔解析，可被搜索过滤）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// 技术栈（add/update 时由引擎从 path 自动探测，派生数据不入表单）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stacks: Vec<crate::stacks::StackInfo>,
}

/// 启动失败 / 异常退出的人话归因码（封闭集合）。引擎只出码不出文案——
/// 文案随界面语言由前端 i18n 渲染（2026-10-11 裁定，替代引擎中文人话口径，
/// 根治英文界面的中英混排）。serde 形状：单元变体 = "port_in_use" 字符串，
/// 带数据变体 = {"crash_loop":{"attempts":5}}。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailReason {
    /// 端口被占用（eaddrinuse / address already in use）
    PortInUse,
    /// 缺少依赖包（cannot find module）
    MissingDependency,
    /// 命令不存在（command not found）
    CommandNotFound,
    /// 命令或路径不存在（enoent / no such file or directory）
    PathNotFound,
    /// 权限不足（eacces / permission denied）
    PermissionDenied,
    /// 非零退出但无法归因（技术细节走 message：exit code N）
    UnexpectedExit,
    /// spawn 即失败（message = OS 错误原文）
    SpawnFailed,
    /// 连续快速崩溃，自动重启放弃（attempts = 连崩次数）
    CrashLoop { attempts: u32 },
    /// 反复自行退出，自动重启放弃
    RepeatedExit,
}

impl FailReason {
    /// spawn 的 io 错误统一落 SpawnFailed：OS 错误原文（message）本身可读，
    /// 细归因的价值在运行时日志侧（humanize 的模式匹配）；单一代码也让
    /// 审计侧「spawn 即失败不另记崩溃」的判定保持精确
    pub fn from_io(_e: &std::io::Error) -> Self {
        Self::SpawnFailed
    }
}

/// 单个服务的实时状态快照。`seq` 单调递增，用于丢弃乱序事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceState {
    pub status: ServiceStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 结构化失败归因（见 [`FailReason`]）；None = 无失败语境。
    /// message 此时是纯技术细节（exit code / OS 错误原文），文案由前端按码渲染
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_reason: Option<FailReason>,
    /// 最近一次进入 Running 的 Unix 毫秒时间戳；运行时长由消费方推算。
    /// 非 Running 状态一律为 None（时长失去意义）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    pub seq: u64,
}

impl ServiceState {
    pub fn initial() -> Self {
        Self {
            status: ServiceStatus::Stopped,
            pid: None,
            exit_code: None,
            message: None,
            fail_reason: None,
            started_at_ms: None,
            seq: 0,
        }
    }
}

/// 日志流来源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogStream {
    Out,
    Err,
}

/// 一行服务输出
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    /// Unix 毫秒时间戳
    pub ts_ms: u64,
    /// 引擎级单调序号：同一行无论经实时事件还是 tail 回放到达，seq 相同——
    /// 前端启动回填与实时流的窗口重叠靠它去重（与 ServiceState.seq 同一思路）
    pub seq: u64,
    pub stream: LogStream,
    pub text: String,
}

/// 状态变更事件（全局广播）
#[derive(Debug, Clone, Serialize)]
pub struct ServiceEvent {
    pub project_id: String,
    pub state: ServiceState,
}

/// 配置变更事件（全局广播；当前仅自动识别访问入口时发出）
#[derive(Debug, Clone, Serialize)]
pub struct ConfigEvent {
    pub project_id: String,
    /// 引擎学习到的访问入口
    pub url: Option<String>,
}

/// 日志事件（全局广播；环形缓冲之外给前端实时流的通道）
#[derive(Debug, Clone, Serialize)]
pub struct LogEvent {
    pub project_id: String,
    pub line: LogLine,
}

/// 列表快照：配置 + 当前状态
#[derive(Debug, Clone, Serialize)]
pub struct ServiceSnapshot {
    pub config: ProjectConfig,
    pub state: ServiceState,
}

/// 进程树资源占用快照（极客模式展示；CPU 为单核百分比之和）
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ResourceStats {
    pub cpu_percent: f32,
    /// 常驻内存字节总和
    pub mem_bytes: u64,
}

/// 接管线索：进程拉起时记录的运行时句柄。独立于用户配置持久化，
/// 应用重启后用于认领仍存活的进程组（核实身份后才接管）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeHint {
    /// 存活进程组 id（== 领头进程 pid）
    pub pgid: u32,
    /// 该代进程的启动时刻（Unix 毫秒），接管后用于运行时长展示
    pub started_at_ms: u64,
}

/// 持久化文件结构
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PersistedStore {
    pub version: u32,
    pub projects: Vec<ProjectConfig>,
    /// 运行时接管线索（serde default：旧存档零迁移）
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub runtime: HashMap<String, RuntimeHint>,
}

/// 生成短随机 id（读 /dev/urandom，避免引入 uuid 依赖）
pub fn new_id() -> String {
    to_hex(&random_bytes_or_time::<8>())
}

/// N 字节随机源：优先 /dev/urandom，读取失败退化为时间熵。
/// 语义保证"要么全随机、要么全时间熵"——绝不部分采用：半随机半零字节的
/// 密钥比纯时间熵更难推理（原先 read_exact 失败被静默吞掉正是这个坑）
pub fn random_bytes_or_time<const N: usize>() -> [u8; N] {
    urandom_bytes::<N>().unwrap_or_else(time_entropy)
}

/// 从 /dev/urandom 读取 N 字节；被信号中断则重试，其余任何失败返回 None
fn urandom_bytes<const N: usize>() -> Option<[u8; N]> {
    use std::io::Read;
    let mut f = std::fs::File::open("/dev/urandom").ok()?;
    let mut buf = [0u8; N];
    loop {
        match f.read_exact(&mut buf) {
            Ok(()) => return Some(buf),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
}

/// 时间熵兜底：urandom 不可用时的最后手段（macOS 上基本不会走到）
fn time_entropy<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, chunk) in buf.chunks_mut(16).enumerate() {
        let v = nanos ^ u128::from(i as u64 + 1);
        chunk.copy_from_slice(&v.to_le_bytes()[..chunk.len()]);
    }
    buf
}

fn to_hex(buf: &[u8]) -> String {
    buf.iter().map(|b| format!("{b:02x}")).collect::<String>()
}

/// 当前 Unix 毫秒时间戳
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_labels_match_product_copy() {
        assert_eq!(ServiceStatus::Starting.human_label(), "正在启动");
        assert_eq!(ServiceStatus::Running.human_label(), "正常运行");
        assert_eq!(ServiceStatus::Stopped.human_label(), "已停止");
        assert_eq!(ServiceStatus::Error.human_label(), "无法启动");
    }

    #[test]
    fn status_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&ServiceStatus::Running).unwrap(),
            "\"running\""
        );
    }

    #[test]
    fn new_id_is_hex_and_unique() {
        let a = new_id();
        let b = new_id();
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn persisted_store_roundtrip() {
        let store = PersistedStore {
            version: 1,
            projects: vec![ProjectConfig {
                id: "abc".into(),
                name: "demo".into(),
                note: None,
                path: "/tmp".into(),
                command: "npm run dev".into(),
                env: Default::default(),
                url: None,
                url_auto: false,
                no_ui: false,
                restart: RestartPolicy::Never,
                tags: vec!["demo".into()],
                stacks: vec![crate::stacks::StackInfo::new("Docker")],
            }],
            runtime: Default::default(),
        };
        let s = serde_json::to_string(&store).unwrap();
        assert!(!s.contains("runtime"), "空线索段不应序列化");
        let back: PersistedStore = serde_json::from_str(&s).unwrap();
        assert!(back.runtime.is_empty());
        assert_eq!(back.projects.len(), 1);
        assert_eq!(back.projects[0].command, "npm run dev");
        assert_eq!(back.projects[0].tags, vec!["demo".to_string()]);
    }

    #[test]
    fn restart_policy_defaults_to_never_and_serializes_snake_case() {
        let json = r#"{"name":"x","path":"/tmp","command":"true"}"#;
        let cfg: ProjectConfig = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.restart, RestartPolicy::Never);
        assert_eq!(
            serde_json::to_string(&RestartPolicy::OnFailure).unwrap(),
            "\"on_failure\""
        );
    }
}
