//! 单服务生命周期管理：spawn、日志管道、优雅退出、进程组强杀。
//!
//! Darwin 特性：子进程以 `process_group(0)` 独立成组（pgid == 子进程 pid），
//! 停止时对整个进程组发信号，保证 `npm run dev` 这类 shell 包裹的调用树整体退出，
//! 不留孤儿。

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

/// 优雅退出的默认宽限期：SIGTERM 后等待这么久才升级 SIGKILL
pub const DEFAULT_STOP_GRACE_MS: u64 = 4000;

/// 自动重启前的退避延迟：给"用户手点停止/编辑"留出窗口，也避免崩溃风暴全速打转
pub const DEFAULT_RESTART_DELAY_MS: u64 = 1000;

/// 存活时长的"快速崩溃"分界：短于该窗口的退出计入连崩预算，达到预算后放弃重启
pub const FAST_CRASH_WINDOW_MS: u64 = 5000;

/// 连续快速崩溃预算：连续这么多次"起来就死"后停止自动重启（防无限崩溃循环）
pub const MAX_FAST_RESTARTS: u32 = 5;

/// 端口探测兜底的延迟：进入 Running 后等这么久再扫监听端口（给服务留启动时间）
pub const LISTEN_PROBE_DELAY_MS: u64 = 3000;

/// 每个服务的共享控制块
pub struct Managed {
    pub config: StdMutex<ProjectConfig>,
    /// start / stop 等生命的互斥窗口，防止并发操作交错
    pub op: tokio::sync::Mutex<()>,
    /// 存活的进程组 id（== 领头的子进程 pid）；None 表示无运行中的子进程
    pub running_pg: Arc<StdMutex<Option<u32>>>,
    /// stop() 已请求标志；waiter 据此把正常退出归类为 Stopped 而非 Error
    pub stop_req: Arc<AtomicBool>,
    /// 人工启停的代次；等待中的自动重启只属于创建它的代次。
    pub control_epoch: AtomicU64,
    /// 本次运行已经从日志取得入口，端口探测应保留该地址。
    log_url_seen: AtomicBool,
    /// 当前状态最新值
    pub state_tx: Arc<watch::Sender<ServiceState>>,
    /// 状态权威读取端。
    ///
    /// 必须常驻：tokio watch 在所有接收者掉线时 `send` 不再保存新值，
    /// 丢掉初始 receiver 会让快照永远停在初始态。
    pub state_rx: StdMutex<watch::Receiver<ServiceState>>,
    /// 每服务事件序号，单调递增，用于前端丢弃乱序
    pub seq: Arc<AtomicU64>,
    /// 输出环形缓冲
    pub ring: Arc<RingBuffer>,
    /// 日志行序号（引擎级共享计数器注入）：tail 回放与实时事件携带同一 seq，
    /// 前端据此去重启动回填与实时流窗口重叠的行（与状态事件的 seq 同一思路）
    pub log_seq: Arc<AtomicU64>,
    /// 日志持久化（logs_dir 未配置时为 None：只进内存环）
    pub logs: Option<Arc<LogPersistor>>,
    /// 配置变更广播（当前仅自动识别访问入口时发出）；由 Engine 创建时注入
    pub config_events_tx: broadcast::Sender<ConfigEvent>,
    /// 自动重启退避延迟（Engine 注入；测试可调短加速用例）
    pub restart_delay_ms: AtomicU64,
    /// 连续快速崩溃计数：存活 >= FAST_CRASH_WINDOW_MS 的退出清零，主动停止也清零
    pub restart_streak: AtomicU32,
    /// 项目已从注册表移除：自动重启任务据此放弃拉起，防止已删除的项目复活
    pub detached: AtomicBool,
    /// 进程为启动时认领的幸存者（无 waiter 监督）：停止时由 stop_service 自行发布终态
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

    /// 项目已从 Engine 注册表移除时调用：阻止在途的自动重启任务复活它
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

    /// 更新状态快照并返回带新 seq 的值（广播由调用方负责）。
    /// started_at 在此处集中收敛：进入 Running 打启动时间戳，其余状态清除。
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

/// 发送信号到进程组；`sig == 0` 用作存活探测
fn signal_pg(pgid: u32, sig: i32) -> bool {
    // SAFETY: 仅调用 libc 的 killpg，参数为合法的整型句柄
    let rc = unsafe { libc::killpg(pgid as libc::pid_t, sig) };
    if rc == 0 {
        return true;
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        false // 进程组已不存在：全部成员已死亡
    } else {
        true // 权限等其它错误，保守视为存活
    }
}

/// 进程组存活探测（接管线索核对与看门狗共用）
pub(crate) fn group_alive(pgid: u32) -> bool {
    signal_pg(pgid, 0)
}

/// 把一行输出写进内存环与日志文件，并推给全局日志广播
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

/// 从一行输出中学习访问入口（Phase 3）：仅当未配置或此前也是自动识别时更新，
/// 用户手动填写的 URL 永不覆盖（"填过即记住"）。学习结果经 ConfigEvent 广播；
/// 落盘为惰性——下次启停等配置操作时随 persist() 写入，崩溃丢失也会在下次
/// 启动时重新学到。
fn maybe_learn_url(managed: &Arc<Managed>, pgid: u32, text: &str) {
    let Some(url) = url_detect::extract_local_url(text) else {
        return;
    };
    let project_id = {
        let mut cfg = managed.config.lock().unwrap_or_else(|e| e.into_inner());
        if *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner()) != Some(pgid) {
            return;
        }
        // 无界面服务（No UI）：不学习访问入口——「打开」语义整个缺席
        if cfg.no_ui {
            return;
        }
        managed.log_url_seen.store(true, Ordering::SeqCst);
        if cfg.url.as_deref() == Some(url.as_str()) {
            return;
        }
        if cfg.url.is_some() && !cfg.url_auto {
            return; // 手动优先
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

/// 端口探测兜底（P1）：日志里学不到地址的"静默服务"（数据库等），
/// 进入 Running 后扫一次进程组的 TCP 监听端口，以"自动"身份回填访问入口。
/// 与日志学习共用同一套语义：手动填写永不覆盖。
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

/// 扫进程组的 TCP LISTEN 端口，多端口时取最小（稳定可预期）。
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

/// 剥离 ANSI 转义序列（CSI / OSC / 两字节转义）。
/// 子进程常输出带色日志（tracing 等）：终端能解释，日志面板只会显示成乱码；
/// 在管道入口统一剥离，顺带让 URL 识别对带色输出更稳。行尾空白一并清理。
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
                // CSI：ESC [ 参数/中间字节，以 0x40–0x7E 终止（如颜色 SGR "m"）
                chars.next();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC：ESC ] ... 以 BEL 或 ESC \ 终止（窗口标题等）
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
                // 其它两字节转义：ESC + 单字符
                chars.next();
            }
        }
    }
    out.trim_end().to_string()
}

/// 单行读取上限：服务输出不含换行的超长串（进度条刷屏、二进制垃圾）时，
/// 在途行缓冲无界增长会吃内存；超限截断标记，后续字节在下一"行"继续处理
const MAX_LINE_BYTES: usize = 64 * 1024;

/// 循环读取一个输出流并逐行记录。
/// 不用 BufReader::lines()：它遇到无效 UTF-8 返回 InvalidData，若按 Err 当
/// EOF 处理会永久哑火——服务打印 latin-1/二进制垃圾即触发。read_until 按
/// 字节读，lossy 解码保日志流不断流。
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
                // 管道错误（EPIPE 等）按流结束处理；中断重试。
                // 无效 UTF-8 不会走到这里（read_until 是字节级的）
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
            text.push_str(" …（超长截断）");
        }
        let text = strip_ansi(&text);
        record_line(&managed, &logs_tx, stream_label, text.clone());
        maybe_learn_url(&managed, pgid, &text);
    }
}

/// 用户登录 shell。GUI 进程的 PATH 极窄，权威 PATH 由 shellenv 模块
/// 抓取并在 spawn 时注入，这里只负责选对 shell 本体。
fn login_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string())
}

/// GUI 进程 PATH 窄：lsof 优先用绝对路径 /usr/sbin/lsof（接管核验与端口探测共用）
pub(crate) fn lsof_path() -> &'static str {
    if std::path::Path::new("/usr/sbin/lsof").exists() {
        "/usr/sbin/lsof"
    } else {
        "lsof"
    }
}

/// 状态流转的公共出口：更新 watch 并广播事件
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

/// 启动服务的完整流程。调用方必须已持有 `managed.op` 锁。
///
/// 成功时内部会再派生两个任务：
/// - stdout / stderr 读管道任务（行级解析 → 环形缓冲 + 日志广播）
/// - waiter 任务：等待子进程退出，清理 pgid 并发布终态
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

    // 新 spawn 回归 waiter 监督：认领标志只在幸存进程存活期间成立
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

    // 会话监督任务：独占 child 直到退出；pgid 清理、终态发布与自动重启都在这里收口。
    // 自动重启在本任务内退避后循环重拉（launch_session），不重新进入 start_service。
    let pg_slot = managed.running_pg.clone();
    let stop_req = managed.stop_req.clone();
    let events = events_tx.clone();
    let logs = logs_tx.clone();
    let mgmt = managed.clone();
    tokio::spawn(async move {
        loop {
            let exit = child.wait().await;
            // macOS 上被信号杀死的进程拿不到 exit code（WIFSIGNALED ⇒ code()=None）
            let code = exit.ok().and_then(|s| s.code());
            let exited_pgid = *pg_slot.lock().unwrap_or_else(|e| e.into_inner());
            // 领头进程退出后仍需收完整个进程组，终态和 pgid 在组消亡后一起更新。
            // stop_service 同时负责其宽限期；自然退出也执行 TERM → KILL。
            if let Some(pgid) = exited_pgid {
                terminate_group(pgid, Duration::from_millis(DEFAULT_STOP_GRACE_MS)).await;
                while group_alive(pgid) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            pg_slot.lock().unwrap_or_else(|e| e.into_inner()).take();

            // 用户主动停止 ⇒ Stopped（不展示 exit code，避免"exit -1"误导），
            // 并归还连崩预算：下一次手动启动从零开始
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
            // 归因只出码（FailReason），message 降为纯技术细节（exit code）——
            // 文案由前端按码渲染，引擎不再产出任何界面语言
            let base = (status == ServiceStatus::Error).then(|| {
                let fail = humanize_exit_reason(&mgmt.ring.last_n(40))
                    .unwrap_or(crate::types::FailReason::UnexpectedExit);
                (
                    Some(format!("exit code {}", code.unwrap_or(-1))),
                    Some(fail),
                )
            });

            // 连崩预算：存活足够久（>= FAST_CRASH_WINDOW_MS）的退出把计数清零重新计
            let uptime_ms = now_ms().saturating_sub(started_at_ms.unwrap_or(0));
            if uptime_ms >= FAST_CRASH_WINDOW_MS {
                mgmt.restart_streak.store(0, Ordering::SeqCst);
            }
            let streak = mgmt.restart_streak.fetch_add(1, Ordering::SeqCst) + 1;

            // 重启资格：OnFailure 只救意外崩溃，Always 连正常退出也拉起（脚本跑完即续跑）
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

            // 退避后拉起；期间用户可能已手动 start/stop/remove，逐一让位
            let delay = mgmt.restart_delay_ms.load(Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if mgmt.detached.load(Ordering::SeqCst) {
                return; // 项目已被删除，不再复活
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
                return; // 终态已被用户操作改变，交还控制权
            }
            match launch_session(&events, &logs, &mgmt).await {
                Ok((next_child, st)) => {
                    child = next_child;
                    started_at_ms = st.started_at_ms;
                }
                // spawn 失败属确定性错误：launch_session 已发布 Error，不再重试
                Err(_) => return,
            }
        }
    });

    Ok(state_snapshot)
}

/// 单次会话：spawn 子进程、接管输出管道、发布 Running 态并返回 child。
/// spawn 失败属确定性错误——发布 Error 后原样返回，调用方不做自动重试。
/// 调用方必须已持有 `managed.op` 锁（自动重启路径同样在锁内调用）。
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
        // 双击启动的 GUI 继承的是 launchd 窄 PATH：显式注入用户 shell 的权威
        // PATH（见 shellenv），npm/cargo 等才与终端行为一致；用户自配 PATH
        // 在其后追加、可覆盖注入值
        .env("PATH", crate::shellenv::shell_path().await);
    // 「将代理传递给服务」（设置 → 网络）：登录 shell 只吃 .zprofile 级
    // rc，.zshrc 里的代理注入（星际之门式）到不了服务进程——开关开启时
    // 补齐代理三件套（含绕过列表），服务自配 env 在其后、可覆盖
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
        // 状态侧只出码 + 技术原文（卡片文案由前端按 FailReason 渲染）；
        // 时间线的 start 动作详情来自 EngineError::Spawn 的 Display
        //（中文前缀 + OS 错误原文），产品人话口径不受界面语言影响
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
        .ok_or_else(|| EngineError::Spawn("未取得进程 pid".into()))?;
    {
        // 与日志学习共用配置锁，旧会话的迟到日志不能修改新会话的识别标记。
        let _config_guard = managed.config.lock().unwrap_or_else(|e| e.into_inner());
        *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner()) = Some(pid);
        managed.log_url_seen.store(false, Ordering::SeqCst);
    }

    // 接管两条输出管道（stdout/stderr 都喂访问入口识别：Uvicorn 等把地址打在 stderr）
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

    // 端口探测兜底：延迟一次扫描，静默服务的访问入口也能被看到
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

/// 停止服务的完整流程。调用方必须已持有 `managed.op` 锁。
///
/// SIGTERM → 宽限期内轮询等待 → 未死则 SIGKILL。
/// 常规进程的终态事件由 waiter 任务统一发布，本函数只负责等它落定；
/// 认领的幸存进程没有 waiter，进程组消亡后由本函数代发终态。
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
    // pgid 可能已被 waiter 清除；继续等待其终态发布，确保返回停止状态。
    let pgid = *managed.running_pg.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pgid) = pgid
        && !terminate_group(pgid, grace).await
    {
        // 保留 pgid 与运行态，允许调用方再次停止。
        if managed.adopted.load(Ordering::SeqCst) {
            m_stop_req_reset(managed);
        }
        return Err(EngineError::Spawn("停止超时未确认：进程仍在运行".into()));
    }

    // 接管进程没有 waiter，由停止操作发布终态。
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

    // 终态由 waiter 发布；给它一点时间落地（含 KILL 兜底后的收尾）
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
            // 极端兜底：waiter 卡死也不至于让 stop 永久挂起。此时状态未确认
            // 落定，不能把 Running 谎报成停止成功——调用方（Agent/前端）需要
            // 知道停止未确认
            return Err(EngineError::Spawn(
                "停止超时未确认：进程仍在运行".to_string(),
            ));
        }
        tokio::time::timeout(Duration::from_millis(50), rx.changed())
            .await
            .ok();
    }
}

/// 完整确认进程组停止；领头进程退出后继续等待剩余成员。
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

/// 信号级快速停止（应用退出路径）：SIGTERM → 短宽限 → SIGKILL，只对进程组
/// 发信号，不等状态发布、不碰 op 锁。调用方随即退出进程，终态已无观察者——
/// stop_service 的完整语义（终态确认最多 5s）曾把 Cmd+Q 拖到 ~9s 无响应。
pub(crate) async fn halt_service(m: &Managed, grace: Duration) {
    m.control_epoch.fetch_add(1, Ordering::SeqCst);
    let Some(pgid) = *m.running_pg.lock().unwrap_or_else(|e| e.into_inner()) else {
        return;
    };
    m.stop_req.store(true, Ordering::SeqCst); // 迟到的 waiter 据此归类 Stopped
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

/// 常见启动故障的人话归因：扫描退出前的输出尾部，命中已知模式给出结构化
/// 归因码（[`crate::types::FailReason`]）。只做有把握的推断（与人话状态同一
/// 原则）；未命中返回 None，由调用方落 UnexpectedExit。引擎不出文案——
/// 文案随界面语言在前端 i18n（2026-10-11 裁定）。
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
            // 早期行提到 enoent，但最新行是 EADDRINUSE：以最新为准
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
