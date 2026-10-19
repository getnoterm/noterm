//! 引擎注册表：项目集合 + 生命周期操作 + 持久化 + 事件/日志广播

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

/// NoTerm 引擎：人和 Agent 共用的"服务是否存活"唯一事实来源（本实例内）。
///
/// 不依赖 Tauri；GUI 壳与未来的 `noterm-mcp` 通过同一引擎实例获得一致状态。
pub struct Engine {
    services: StdMutex<HashMap<String, Arc<Managed>>>,
    order: StdMutex<Vec<String>>,
    events_tx: broadcast::Sender<ServiceEvent>,
    config_events_tx: broadcast::Sender<ConfigEvent>,
    logs_tx: broadcast::Sender<LogEvent>,
    /// 项目集合结构变化（增/删/改配置；不含运行状态）——托盘菜单重建等消费方用
    projects_changed_tx: broadcast::Sender<()>,
    /// CLI 工具清单域（平行域：独立类型/持久化/事件，不与项目域共享任何结构）
    pub(crate) cli: crate::cli::CliState,
    /// 持久化互斥：不同项目的启停持各自 op 锁、会并发走到 persist，交错的
    /// tmp 写入 + rename 可能提交被截断的半档（下次启动回退 .bak = 丢全部配置）
    persist_lock: StdMutex<()>,
    /// 日志行单调序号（跨项目共享，注入每个 Managed）：行序全局唯一，
    /// 项目删除重建也不会回绕（前端按 seq 去重依赖这一点）
    log_seq: Arc<AtomicU64>,
    persist_path: Option<PathBuf>,
    /// 每项目日志持久化目录（logs/<id>.log）；None 时日志只进内存环
    logs_dir: Option<PathBuf>,
    stop_grace_ms: AtomicU64,
    restart_delay_ms: AtomicU64,
    /// 接管线索：运行中进程的 pgid 快照（随 persist 落盘，重启后认领幸存进程用）
    runtime_hints: StdMutex<HashMap<String, crate::types::RuntimeHint>>,
    /// sysinfo 采样器：跨调用持有，保证 CPU% 有可比对的上一帧
    sys: StdMutex<sysinfo::System>,
    // ---------- 实时体检（详情页右栏）数据：环全部由后台观察任务填充 ----------
    /// 每项目资源采样环（3s 一帧，约近 5 分钟）；仅运行中项目进样
    metrics: StdMutex<HashMap<String, VecDeque<MetricsSample>>>,
    /// 每项目最近一次采样的进程树行（仅运行中有效；停止后清空）
    proc_rows: StdMutex<HashMap<String, Vec<ProcRow>>>,
    /// 每项目访问探活环（约 10s 一次）
    probes: StdMutex<HashMap<String, VecDeque<ProbeRecord>>>,
    /// 动态事件环（全局；启动时从事件文件回填，之后内存为准、追加落盘）
    events: StdMutex<VecDeque<AuditEvent>>,
    /// 动态事件落盘（persist_path 同目录 events.jsonl；None 时仅内存）
    events_log: Option<crate::metrics::EventLog>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Engine {
    /// `persist_path` 传入时，增删改项目会自动写盘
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

    /// 测试专用：覆盖优雅退出宽限期，缩短用例时长
    pub fn set_stop_grace(&self, d: Duration) {
        self.stop_grace_ms
            .store(d.as_millis() as u64, Ordering::SeqCst);
    }

    /// 测试专用：调短自动重启退避（对既有与后续创建的项目都生效）
    pub fn set_restart_delay(&self, ms: u64) {
        self.restart_delay_ms.store(ms, Ordering::SeqCst);
        let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
        for m in map.values() {
            m.restart_delay_ms.store(ms, Ordering::SeqCst);
        }
    }

    /// 统一的 Managed 构造入口：把当前重启退避延迟、日志序号与日志持久器注入新项目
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

    /// 从持久化文件恢复项目列表（文件不存在时返回空引擎）。
    /// stacks 是派生数据：载入时按当前目录重新探测——旧版存档没有该字段也能补齐，
    /// 应用关闭期间目录清单变化同样自愈。
    /// 载入后随即认领幸存进程：上次运行拉起、退出后仍存活的进程组以 Running 态接管。
    pub fn load(persist_path: PathBuf) -> Self {
        Self::load_inner(persist_path, None)
    }

    /// 同 [`Engine::load`]，但挂载每项目日志持久化目录：载入项目后把各项目的
    /// 历史输出从 `logs/<id>.log` 回填进内存环（前端经 tail_logs 拉取展示）。
    pub fn load_with_logs(persist_path: PathBuf, logs_dir: PathBuf) -> Self {
        Self::load_inner(persist_path, Some(logs_dir))
    }

    fn load_inner(persist_path: PathBuf, logs_dir: Option<PathBuf>) -> Self {
        let mut engine = Self::new(Some(persist_path.clone()));
        engine.logs_dir = logs_dir;
        if let Some(dir) = &engine.logs_dir
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            // 目录建不出来就降级为仅内存日志，不阻断启动
            eprintln!("日志目录创建失败（降级为仅内存日志）：{e}");
            engine.logs_dir = None;
        }
        // 动态事件落盘挂载 + 历史回填（与存档同目录 events.jsonl）
        engine.events_log = Some(crate::metrics::EventLog::new(
            persist_path.with_file_name("events.jsonl"),
        ));
        // CLI 域两层持久化（与项目存档同目录；cache 可重建、user 永不）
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
                // 坏档先改名保留再返回空引擎：直接当空会让首次 persist 静默
                // 覆盖原文件，单次瞬态坏读就丢掉全部项目配置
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
        // 历史日志回填：文件 → 内存环（前端启动后经 tail_logs 拉取最近若干行）；
        // 每行从共享计数器领序号，与之后的实时行保持单调（前端按 seq 去重依赖）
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

    /// 配置变更订阅（当前仅访问入口自动识别时发出）
    pub fn subscribe_config_events(&self) -> broadcast::Receiver<ConfigEvent> {
        self.config_events_tx.subscribe()
    }

    /// 项目集合结构变化订阅（增/删/改配置时发出，载荷为空——消费方自行拉取全量）
    pub fn subscribe_projects_changed(&self) -> broadcast::Receiver<()> {
        self.projects_changed_tx.subscribe()
    }

    pub fn subscribe_logs(&self) -> broadcast::Receiver<LogEvent> {
        self.logs_tx.subscribe()
    }

    // ---------- CLI 工具清单域（平行域委托；语义见 cli 模块文档） ----------

    /// 动作输出实时订阅（壳层转发为 cli-action-log 全局事件）
    pub fn subscribe_cli_logs(
        &self,
    ) -> tokio::sync::broadcast::Receiver<crate::cli::CliActionLogEvent> {
        self.cli.subscribe_logs()
    }

    /// 某工具最近一次动作的输出留档（详情页冷开时补齐尾巴）
    pub fn cli_action_log(&self, key: &str) -> Option<crate::cli::CliActionLog> {
        self.cli.action_log(key)
    }

    pub fn cli_snapshot(&self) -> crate::cli::CliSnapshot {
        self.cli.snapshot()
    }

    /// 扫描是否进行中（UI 显示扫描态 / 端点防重入）
    pub fn cli_scanning(&self) -> bool {
        self.cli.scanning()
    }

    pub fn subscribe_cli_events(&self) -> broadcast::Receiver<crate::cli::CliEvent> {
        self.cli.subscribe()
    }

    /// server 查回注册表最新版后的"告知"入口（网络只在边缘）
    pub fn set_cli_latest(&self, latest: HashMap<String, Option<String>>) {
        self.cli.set_latest(latest);
    }

    /// server 查回注册表**元数据**（版本 + 简介/License）后的"告知"入口
    ///（语义见 `CliState::set_meta`；引擎自己不发网络请求）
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

    /// 人工层写入（仅 GUI；无 HTTP/MCP 入口）
    pub fn cli_set_user(&self, key: &str, patch: crate::cli::CliUserPatch) -> bool {
        self.cli.set_user(key, patch)
    }

    /// 集成测试专用：直接植入一个工具条目（server 侧测试需要造带包语义的
    /// 可查工具，而扫描/上报路径都到不了那个形状）。生产代码不得调用。
    #[doc(hidden)]
    pub fn seed_cli_tool(&self, tool: crate::cli::CliTool) {
        self.seed_cli_tools([tool]);
    }

    /// 批量版 [`Engine::seed_cli_tool`]：一次 apply_scan 落齐。逐个单种会
    /// 互相清掉——apply_scan 语义是"本轮没扫到的移除"（防卸载残留），
    /// 多工具测试场景必须一把进（集成测试踩过）。
    #[doc(hidden)]
    pub fn seed_cli_tools(&self, tools: impl IntoIterator<Item = crate::cli::CliTool>) {
        let fresh: HashMap<String, crate::cli::CliTool> =
            tools.into_iter().map(|t| (t.key.clone(), t)).collect();
        self.cli.apply_scan(fresh);
    }

    /// 演示用 ISO 8601 时间戳（now 起往前 n 天，UTC 零点整——形状真实即可；
    /// 无 chrono 依赖，days→公历日期用 civil_from_days 算法手写）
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

    /// NOTERM_SEED_DEMO 验收辅助：注入演示 CLI 工具（demo: 前缀键，跨扫描保留）。
    /// 覆盖全部来源/状态/多 bin 包/归因形态 + Agents 域演示形态（名录命中
    /// ——含 2026-09-28 扩充的 scoped 包名/裸 bin 形态、反向索引、独立安装
    /// 的文件大小/签名），供 UI 验收与二期动作联调——不动真实扫描结果、
    /// 不写人工层。幂等：重复调用不产生重复条目。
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
            // 有新版本（accent）+ Agent 归因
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
            // 已是最新 + 人工归因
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
            // 多 bin 包（brew ffmpeg 家族聚合为一项）+ 未检查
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
            // cargo + 推断归因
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
                    evidence: Some("brew install ripgrep · 时间吻合".into()),
                    ..Default::default()
                },
            ),
            // 独立二进制 + 版本未知（文件大小/签名/Agent 归因在下方补齐）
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
        // 演示 Agent（名录命中形态）：codex——@openai/codex 是内置名录成员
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
        // P1 Agent 元数据演示：登录态 + MCP 挂载名单（含 noterm 自举形态
        // ——「已接入 NoTerm」徽标的数据源；exa/playwright 是常见的第三方
        // MCP server 形态）
        codex.login_state = Some(true);
        codex.mcp_servers = Some(vec!["noterm".into(), "exa".into(), "playwright".into()]);
        tools.push(codex);
        // 演示 Agent（2026-09-28 名录扩充形态）：kimi——scoped 包名命中
        // （Kimi Code，@moonshot-ai/kimi-code）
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
        // 演示 Agent（2026-09-28 名录扩充形态）：dsh——DeepSeek Harness 的
        // 裸 bin 命中（源码安装无包名；与工具域演示的 dws 是两个条目）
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
        // 既有条目的 Agents 域增强：claude 也是名录成员（Known）；gh 带
        // registry 简介/License 与版本历史（详情行与时间线演示；brew 源在
        // 真实链路无逐版时间——演示数据仅供视觉验收）；dws 换 Agent 归因
        // （codex 详情的反向索引行）+ 独立安装的文件大小与未签名结论（警告点
        // 演示）。used_by 不做演示（demo-http 项目在 /tmp，无依赖证据可索引；
        // Tools×Projects 双向挂载的真实链路由测试与真机覆盖）
        for t in &mut tools {
            match t.name.as_str() {
                "claude" => t.agent_confidence = Some(AgentConfidence::Known),
                "gh" => {
                    t.description = Some("GitHub 官方命令行工具".into());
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

    /// NOTERM_SEED_DEMO 未设时的启动净化：清掉历史验收会话烙进档的 `demo:`
    /// 前缀假条目——演示条目只在带 env 的会话里存在（seed 后跨扫描保留），
    /// 无 env 的会话（含正式包）不能让假数据混在真实清单里。壳 setup 在
    /// 首扫前调用。返回是否清掉了条目。
    pub fn purge_cli_demo(&self) -> bool {
        self.cli.purge_demo_entries()
    }

    /// 后台扫描 CLI 清单（防重入）。由壳 setup 与 server scan 端点驱动，
    /// 绝不放在启动关键路径上——shellenv 抓真实 PATH 本身就要起子进程。
    pub async fn run_cli_scan(self: Arc<Self>) {
        loop {
            // CAS 防重入：check-then-set 在并发触发（HTTP scan 端点 + 壳命令 +
            // 动作后重扫）下会双双放行。被挡下的请求不能静默丢弃（2026-10-05
            // codex 事故：动作后重扫撞上在途扫描被吞，npm 半更新窗口里丢的
            // 条目从此再无自愈机会）——登记补跑标记，本轮收尾后由当前持有
            // 者续跑一轮，保证最后一个请求者的扫描一定落地
            if !self.cli.start_scanning() {
                self.cli.request_scan_redrive();
                // 竞速窗口复查：登记与持有者收尾之间没有公共锁，存在
                // t1(CAS 失败) < t2(持有者 set_scanning(false)) <
                // t4(持有者 take 到 false 退出) < t3(本任务置位) 的交错——
                // 标记落在已无人再读的位置，请求照样丢。置位后回查
                // scanning：已 false 说明持有者恰在空隙收尾，本任务亲自
                // 接管补跑（continue 重走 CAS）。无活锁：回查通过后重抢
                // CAS——竞争者抢到则本任务退位（对方收尾必 take 到刚置的
                // 标记再续跑一轮），无人抢到则本任务接管扫描；两条路都
                // 收敛，最坏多跑一轮，不会空转。
                if !self.cli.scanning() {
                    continue;
                }
                return;
            }
            let path = crate::shellenv::shell_path().await;
            // 已有签名结论且文件大小未变的身份键不重探（对齐 version 保留语义
            // ——codesign 是子进程，独立工具多时每轮全量重跑纯属浪费）；大小
            // 变化即失效：独立工具自升级换二进制后，旧签名结论对不上新文件，
            // 必须重探。旧条目无大小（升级前的缓存）无法证不变 → 重探一次后
            // 快照里就有大小，后续轮次恢复快路径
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
            // Agent 元数据（登录态 + MCP 挂载）在管线尾部补齐：仅对识别为
            // Agent 的条目跑（省 IO），纯 fs 读（agent_meta.rs，零子进程零网络）
            crate::cli::agent_meta::enrich(&mut fresh).await;
            // 名录 Agent 缺失判定（0.9.1 ④）：家目录配置证据在场但本轮一条
            // 都没扫到的适配器 kind——apply_scan 据此保留上一轮的旧条目并打
            // cli_missing 标（缺失可见，二进制回来即自愈）。判定读上一轮
            // 缓存快照（必须赶在 apply_scan 消费 fresh 之前）；纯 fs 存在性
            // 读（至多 6 个 stat），不值得 spawn_blocking
            let missing_agents = {
                let prev = self.cli.tools_snapshot();
                let home = std::env::var("HOME").unwrap_or_default();
                crate::cli::agent_meta::detect_missing(&prev, &fresh, std::path::Path::new(&home))
            };
            // Tools×Projects 依赖索引（P1 循环 B，dep_index.rs）：项目目录的
            // node_modules/.bin 软链 + Cargo.toml 声明 → 包名索引。used_by 挂在
            // fresh 上随 apply_scan 一次性入表（每轮整轮覆盖）；项目侧
            // ProjectLocalTools 存 CliState 随快照出。项目增删改的重算走下一轮
            // 扫描（MVP 不做实时）；fs 读打包 spawn_blocking 对齐扫描纪律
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
            // 收尾接补跑：扫描期间被挡下的请求在此兑现（无请求则退出）
            if !self.cli.take_scan_redrive() {
                return;
            }
        }
    }

    /// Tools×Projects 依赖索引的项目侧来源（注册序：(id, 名称, 根目录)）。
    /// 只读配置三字段，不碰运行态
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

    /// 进行中的 CLI 动作（key → 动作）；UI 局部 spinner 依据
    pub fn cli_active_actions(
        &self,
    ) -> std::collections::HashMap<String, crate::cli::action::CliAction> {
        self.cli.active_actions.snapshot()
    }

    /// 执行 CLI 工具动作（更新/卸载/独立工具删除）——**仅 GUI 入口**（无
    /// HTTP/MCP 端点，产品设计 §八权限红线）。命令按来源构造
    /// （action::action_command），注入用户真实 PATH（与 launch_session 同
    /// 链路）；同族动作经 [`Self::run_queued_cli_action`] 串行排队（0.9.1 ①：
    /// npm 系/brew/cargo 各一条队，防半更新目录交叉竞争）；成功后触发重扫
    /// 让新版本立即可见。Remove 走废纸篓通道（[`Self::run_cli_remove`]，
    /// 不入队）。返回 Err(人话原因) 给前端 toast。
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
        // 缺失态条目的动作面（0.9.1 ④）：CLI 已不在本机（家目录配置还在，
        // 清单保留为缺失态）——没装无可更新/卸载，人话拒绝且不进场（不登记
        // 动作、不起子进程）。前端隐藏动作按钮是主路径，这里是兜底防线。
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

        // per-key 防重入保持在请求时刻（insert_if_absent）：排队等待发生在
        // 队内，不在入口——放宽会造成双击重入
        if !self.cli.active_actions.insert_if_absent(key, action) {
            return Err(CliRunError::bare("action_in_progress"));
        }
        self.cli.bump_event();

        let kind = if action == crate::cli::action::CliAction::Update {
            "update"
        } else {
            "uninstall"
        };
        let (path, result) = self
            .run_queued_cli_action(tool.source, key, kind, &cmd, 180)
            .await;
        self.cli.active_actions.remove(key);
        // 动作登记清了必须有事件兜底：重扫无变化时 apply_scan 不 bump，
        // 没有这一下 spinner 会永远挂着
        self.cli.bump_event();

        match result {
            Ok(()) => {
                // 先即时回填这一个工具的新版本（秒级可见），再走全量重扫
                //（要数秒：shellenv + 取证大读 + 全 PATH 遍历）
                self.refresh_cli_version_now(key, &path).await;
                self.run_cli_scan().await;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// 动作执行核心 + 同源串行队列（0.9.1 ①）：acquire（同族排队）→ begin
    /// 日志 → spawn → end 日志，返回 (PATH, 结果) 供调用方收尾复用。
    ///
    /// 队列语义（迭代规划 §二定案）：
    /// - **持槽区间 = 动作执行生命周期**（spawn 到日志 end 广播完）——即时
    ///   版本回填与全量重扫刻意留在队外收尾，下一个排队动作不该等一轮
    ///   数秒到数分钟的全量扫描；
    /// - **begin 在真正启动时才发**：排队者不发假开始（UI 的 v1 busy 态由
    ///   active_actions 的请求时刻登记承担，不区分排队/执行）；
    /// - **失败不堵队**：槽位无论动作成败都在 end 后释放，后续照常执行。
    ///
    /// 不入队的来源（action::ActionLane::of 为 None，如 Remove/独立工具）
    /// 恒直通。
    async fn run_queued_cli_action(
        &self,
        source: crate::cli::CliSource,
        key: &str,
        kind: &str,
        cmd: &crate::cli::action::ActionCommand,
        timeout_secs: u64,
    ) -> (String, Result<(), CliRunError>) {
        // 同源串行队列：同族动作在此排队等槽（None = 不入队的来源，直通）。
        // permit 持有到函数返回（end_action_log 之后）自然释放——即时回填
        // 与全量重扫在队外收尾，不占着槽让下一个动作等一轮全量扫描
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

    /// 删除独立工具（P1 循环 C，**仅 GUI 入口**——与更新/卸载同一权限红线）：
    /// macOS **废纸篓**语义（osascript 请 Finder 移入 Trash，可恢复）。
    /// 资格（action::removable_standalone）：仅 Standalone/Unknown 且无包名
    /// ——有包管理器可退的工具走卸载矩阵，不归废纸篓管。
    ///
    /// 防护与收尾对齐动作命令模式：真实 PATH 注入（osascript 是系统二进制，
    /// 无 jconsole 类陌生二进制副作用）、kill_on_drop + 进程组击杀、
    /// stdin null、10s 超时（Finder 挪一个文件用不了更久；忙等即失败）。
    /// **绝不 rm 兜底**：删除是不可逆级别的破坏性动作（Trash 可恢复、rm
    /// 不能），osascript 失败时静默降级成 rm 等于把"可撤销"承诺偷换成
    /// "不可撤销"——失败就失败，人话报错让用户重试。成功后：条目即时从
    /// 清单移除（CliState::remove_tool，秒级可见）+ 全量重扫收尾（对齐卸载
    /// 动作；扫描自然不再收录已入 Trash 的二进制）+ 动作输出留档
    /// （kind="remove"，失败卡长驻的既有形态）。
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
        // inject_proxy=false：废纸篓是纯本地 Finder 动作，不做代理注入——
        // 代理解析的 shell dump 首次可达数秒（SHELL_PROBE_TIMEOUT 兜底 8s），
        // 会吃死 10s 删除预算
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
        // 动作登记清了必须有事件兜底：重扫无变化时不 bump，spinner 会挂
        self.cli.bump_event();

        match result {
            Ok(()) => {
                // 清单即时移除（人工层保留：重装回来配置还在，与卸载语义一致）
                self.cli.remove_tool(key);
                // 重扫收尾（与卸载动作同链路：used_by 等派生索引一并重算）。
                // 已知边界（评审 P2-4，窄竞态暂不修）：若删除瞬间恰有一轮扫描
                // 在途，其 apply_scan 可能带着"已入 Trash 之前的盘点"把条目
                // 重植回来（幽灵条目），下一轮扫描自然清掉——只影响一次刷新
                // 的显示，文件本身不会被复活，不构成数据问题
                self.run_cli_scan().await;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// 升级成功后的即时版本回填：只探这一个二进制的 `--version` 并就地写入
    /// version、立刻广播。全量重扫要数秒，空窗期详情页还挂着旧的
    /// "本地 → 最新"对比态，用户会以为升级没生效（真机 dws 反馈）。
    /// shell_path 复用动作执行时已抓的，不再额外起 shell。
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

    /// 详情页"子命令"卡的数据源：按需抓 `--help`/`-h` 输出并解析子命令
    ///（防护同版本探测；不进扫描——只在用户真正打开详情时花这一次子进程）。
    /// 结果缓存进工具条目（Some(空) 也落盘：拉过没内容就不再重试），
    /// 事件回流后卡片出现。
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
        // 手册全文直供（不解析不缓存，owner 2026-09-27 裁定）：每次打开都
        // 实时跑三通道（--help → -h → help），原文即真相
        crate::cli::scan::capture_help(&tool.path, &path_env, 3)
            .await
            .ok_or_else(|| CliRunError::bare("help_unavailable"))
    }

    /// 执行人工层自定义命令（二期）——**仅 GUI 入口**。check：跑用户配置的
    /// 检查命令，从输出解析版本号写入 latest（驱动状态机比对）；解析失败
    /// 返回原始首行供展示，状态不动。update：跑升级命令，成功后重扫取新版本。
    /// update 分支同样走同源串行队列（0.9.1 ①）——自定义升级命令可能与
    /// 同族的包管理器动作交叉改写同一全局目录；check 是只读探测，不入队。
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
            // 同源串行队列（仅 update）：条目已消失（无来源可得）或来源不
            // 入队（独立工具——自定义命令的常态用户）时恒直通
            let lane_source = if is_update {
                self.cli.tools_snapshot().get(key).map(|t| t.source)
            } else {
                None
            };
            let _lane = match lane_source {
                Some(s) => self.cli.action_lanes.acquire(s).await,
                None => None,
            };
            let path = crate::shellenv::shell_path().await;
            let timeout = if is_update { 300 } else { 30 };
            // 动作输出留档与广播：check 只跑 30s 也记录（完整输出比 toast 第一行有用）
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
            // 动作登记清了必须有事件兜底（重扫无变化时不 bump，spinner 会挂）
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
                    // 自升级改写了二进制：先即时回填（秒级可见），再全量重扫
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

    /// 跑一行用户命令（/bin/sh -c；stdout+stderr 合并返回；进程组击杀防
    /// 孤儿——`run_child`：超时 killpg 清整组，sh 拉起的孙进程不残留）
    async fn spawn_shell_command(
        cmd: &str,
        path_env: &str,
        timeout_secs: u64,
        on_chunk: impl FnMut(Vec<u8>) + Send,
    ) -> Result<String, CliRunError> {
        let mut proc = tokio::process::Command::new("/bin/sh");
        proc.arg("-c").arg(cmd).env("PATH", path_env);
        // 代理环境注入（0.9.2 评审补）：用户自定义的 check/update 命令走
        // /bin/sh（非登录 shell，不吃 rc 注入），与包管理器动作同病——
        // 终端里能跑通的命令在应用里直连失败；同款注入对齐终端语义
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
            // 分隔符不能省：stdout 无尾换行时两段黏连成一行，检查命令的
            // "Current/Latest" 双行输出会被解析成一行、版本取错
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

    /// 跑一个动作命令到结束（输出截尾带回；进程组击杀防超时留孤儿子进程
    /// ——`run_child`：npm/brew 的 postinstall 拉起的孙进程也要一并清场）。
    /// timeout 由调用方给：包管理器动作 180s（brew 升级可以很慢），
    /// 删除（osascript 挪一个文件）10s。
    async fn spawn_cli_action(
        cmd: &crate::cli::action::ActionCommand,
        path_env: &str,
        timeout_secs: u64,
        inject_proxy: bool,
        on_chunk: impl FnMut(Vec<u8>) + Send,
    ) -> Result<(), CliRunError> {
        let mut proc = tokio::process::Command::new(&cmd.program);
        proc.args(&cmd.args).env("PATH", path_env);
        // 代理环境注入（0.9.2）：npm/brew/cargo 只认环境变量，GUI 干净环境
        // 直连在代理用户的网络上必死（终端 3s、应用 180s 超时的根因）；
        // 注入值 = 设置 → 网络三态的当前解析（Auto 复刻终端环境）。
        // inject_proxy=false 供纯本地命令（废纸篓 osascript）跳过——
        // 代理解析的 shell dump 有秒级延迟，别花在不上网的命令上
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

    // ---------- 配置管理 ----------

    /// 新增项目；`config.id` 为空时自动生成。返回最终 id。
    pub async fn add_project(&self, mut config: ProjectConfig) -> EngineResult<String> {
        if config.id.is_empty() {
            config.id = new_id();
        }
        let id = config.id.clone();
        if !valid_id(&id) {
            return Err(EngineError::Spawn(format!(
                "项目 id 只能包含字母、数字、下划线或连字符（≤64 字符）：{id}"
            )));
        }
        if config.name.trim().is_empty() {
            return Err(EngineError::Spawn("项目名称不能为空".into()));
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

    /// 更新项目配置（名称/命令/环境变量等）。运行中的服务不受影响，下次启动生效。
    pub async fn update_project(&self, mut config: ProjectConfig) -> EngineResult<()> {
        // 与 add 同口径：HTTP API 是第一人格，不能只靠前端表单兜底
        if config.name.trim().is_empty() {
            return Err(EngineError::Spawn("项目名称不能为空".into()));
        }
        let m = self.get(&config.id)?;
        config.stacks = crate::stacks::detect_stacks(std::path::Path::new(&config.path));
        *m.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
        self.persist();
        self.notify_projects_changed();
        Ok(())
    }

    /// 删除项目：运行中则先停止。
    pub async fn remove_project(&self, id: &str) -> EngineResult<()> {
        let m = self.take(id)?;
        let _ = stop_inner(&self.events_tx, m.clone(), self.grace()).await; // 未在运行时忽略 NotRunning
        if let Some(p) = &m.logs {
            p.remove_file(); // 项目没了，日志文件一并清掉
        }
        self.runtime_hints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        // 实时体检数据一并清掉：采样环/树/探活随项目消失，事件从全局环里滤除
        // （事件文件里的旧行不动，随截半压实自然老化）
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

    // ---------- 生命周期 ----------

    /// 启动服务。`by` 归因操作者（GUI/API/MCP/系统），进详情页动态时间线。
    pub async fn start(&self, id: &str, by: Actor) -> EngineResult<crate::types::ServiceState> {
        let m = self.get(id)?;
        let _g = m.op.lock().await;
        let result = start_service(&self.events_tx, &self.logs_tx, &m).await;
        match &result {
            Ok(_) => self.record_event(id, by, "start", None),
            Err(e) => self.record_event(id, by, "start", Some(short_detail(&e.to_string()))),
        }
        if result.is_ok() {
            // persist 派生认领线索：应用无论怎么退出，重启后都能认回幸存进程
            self.persist();
        }
        result
    }

    pub async fn stop(&self, id: &str, by: Actor) -> EngineResult<crate::types::ServiceState> {
        let m = self.get(id)?;
        let state = stop_inner(&self.events_tx, m, self.grace()).await;
        match &state {
            Ok(_) => self.record_event(id, by, "stop", None),
            // 未运行时的"停止"是空操作，不进时间线；超时等真实失败要记
            Err(e) if !matches!(e, EngineError::NotRunning | EngineError::Starting) => {
                self.record_event(id, by, "stop", Some(short_detail(&e.to_string())))
            }
            _ => {}
        }
        // 惰性落盘：清除认领线索，并把日志识别到的访问入口一并写入
        self.persist();
        state
    }

    pub async fn restart(&self, id: &str, by: Actor) -> EngineResult<crate::types::ServiceState> {
        // 内部走 raw 版本：一次重启在时间线是一条动作，不是 stop+start 两条
        if let Err(EngineError::NotRunning | EngineError::Starting) = self.stop_raw(id).await {
            // Error 态的残留 waiter 尚未落地时也允许直接重启
        }
        let result = self.start_raw(id).await;
        match &result {
            Ok(_) => self.record_event(id, by, "restart", None),
            Err(e) => self.record_event(id, by, "restart", Some(short_detail(&e.to_string()))),
        }
        result
    }

    /// 批量重启当前运行中的服务（设置 → 网络「重启 N 个服务」）：
    /// 逐个串行（并发重启会同时打满 CPU/端口竞争，串行也最贴近用户逐个
    /// 手点的语义）。返回 (成功数, 失败的 (名称, 错误))；未运行返回 0。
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

    /// 不进时间线的启动（restart 内部、自动重启路径经 run_metrics_watch 的
    /// 状态翻转另有归因策略时使用）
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

    /// 停止全部运行中/启动中的服务（宿主退出前清理，防止孤儿进程占端口）。
    /// 并发停止、互不阻塞；未运行的自动跳过。
    pub async fn stop_all(&self) {
        let targets: Vec<Arc<Managed>> = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            // 终态也可能有等待中的自动重启，逐项停止会同时取消这些任务。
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
        // 停止后清 pgid，persist 派生的认领线索随之消失
        self.persist();
    }

    /// 应用退出路径的快速停止：只发信号、不等终态（短宽限后 SIGKILL）。
    /// stop_all 的完整语义（终态确认 + 存档清理）对"进程即将退出"是纯浪费——
    /// 无视 SIGTERM 的服务曾把 Cmd+Q 拖到 ~9s 无响应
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

    /// 清空项目日志：内存环 + 日志文件一起清（UI「清空」/Agent 清理用）
    pub fn clear_logs(&self, id: &str) -> EngineResult<()> {
        let m = self.get(id)?;
        m.ring.clear();
        if let Some(p) = &m.logs {
            p.truncate();
        }
        Ok(())
    }

    /// 取某项目最近 n 行日志（旧→新）
    pub fn tail_logs(&self, id: &str, n: usize) -> EngineResult<Vec<crate::types::LogLine>> {
        Ok(self.get(id)?.ring.last_n(n))
    }

    // ---------- 实时体检（详情页右栏：资源/探活/动态） ----------

    /// 记一条动态事件：内存环 + 追加落盘。IO 失败静默（持久化不影响主链路）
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

    /// 某项目最近 n 条动态事件（旧→新）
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

    /// 详情页实时体检回填：打开即有完整历史（曲线/进程树/探活/动态），
    /// 无热身期。之后前端按 3s 轮询同一接口——历史归引擎所有，视图切页签/
    /// 返回画廊随便销毁重建，曲线不断线。
    /// 进程树仅运行中返回；采样环跨停止保留（"停止前的最后曲线"有排查价值）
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

    /// 环尾段读取（旧→新）
    fn ring_tail<T: Clone>(map: &HashMap<String, VecDeque<T>>, id: &str, n: usize) -> Vec<T> {
        map.get(id)
            .map(|q| q.iter().rev().take(n).rev().cloned().collect())
            .unwrap_or_default()
    }

    /// 实时体检观察任务：宿主在 async 运行时里拉起（GUI 壳 setup 后 spawn）。
    /// 一个循环三件事：
    /// ① 每 3s 对运行中项目采样资源（树合计 + 进程行）推进环；
    /// ② 约每 9s 对配置了访问入口的运行中项目做一次 HTTP 探活；
    /// ③ 订阅状态/配置事件，把引擎自主行为（崩溃/自行退出/识别入口）记入动态
    ///    ——GUI/API/MCP 动作由各自调用点归因记录，这里只兜引擎自己的。
    pub async fn run_metrics_watch(self: Arc<Self>) {
        let mut ev_rx = self.subscribe_events();
        let mut cfg_rx = self.subscribe_config_events();
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // no_proxy：探测对象恒为本地服务（127.0.0.1），绝不能被 http_proxy 等
        // 环境代理劫持——代理回程的 502 会把正常服务误报为异常、延迟失真
        // （2026-10-11 带代理 shell 跑 dev 的实录，probe 单测同场翻车实证）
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
                        // 自动识别访问入口：明细只带端口段（:5173），完整地址在配置里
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

    /// 一轮资源采样：只对运行中项目进行；无运行项目时不碰进程表（空转零成本）。
    /// CPU 差值需要全表上一帧，无法只刷目标树（sysinfo 采样机制下限）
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
                // 领头进程瞬时不可见（崩溃瞬间）：树清空，采样环保留——
                // "停止前的最后一段曲线"有排查价值
                None => {
                    rows.remove(&id);
                }
            }
        }
    }

    /// 一轮访问探活：GET 访问入口，状态码 + 延迟进环。连接失败与 4xx/5xx
    /// 都记录（能连上但 500 与连接被拒是两种不同的信号）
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

    /// 状态事件 → 引擎自主行为归档（崩溃/自行退出）。用户与 Agent 的动作
    /// 由 start/stop/restart 调用点归因，这里只兜引擎自己的：
    /// - stop 在途 / 接管会话的终态：动作点已记录（接管崩溃在 adopt_watch_tick）；
    /// - spawn 失败（消息前缀固定）：start 动作自带失败详情，不另记崩溃；
    /// - 自动恢复不单独记事件：非接管会话的重启不经 engine.start，无法可靠
    ///   区分"自动"与"用户手动"，按「只做有把握的归因」原则放弃（状态徽章
    ///   已反映恢复后的 Running）。
    fn audit_state_change(&self, ev: ServiceEvent, last: &mut HashMap<String, ServiceStatus>) {
        let prev = last.insert(ev.project_id.clone(), ev.state.status);
        if prev == Some(ev.state.status) {
            return; // 无翻转不记
        }
        let managed = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&ev.project_id).cloned()
        };
        let Some(m) = managed else {
            return; // 项目已删
        };
        if m.stop_req.load(Ordering::SeqCst) || m.adopted.load(Ordering::SeqCst) {
            return;
        }
        match ev.state.status {
            ServiceStatus::Error => {
                // spawn 失败的"start 动作已带失败详情"，按结构化归因判定
                //（旧实现匹配中文消息前缀，文案一改抑制就失效）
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

    // ---------- 内部 ----------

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
        // 标记剥离：阻止在途的自动重启任务把已删除的项目复活
        m.detach();
        Ok(m)
    }

    fn grace(&self) -> Duration {
        Duration::from_millis(self.stop_grace_ms.load(Ordering::SeqCst))
    }

    /// 广播项目集合结构变化（无订阅者时静默）
    fn notify_projects_changed(&self) {
        let _ = self.projects_changed_tx.send(());
    }

    fn persist(&self) {
        let Some(path) = &self.persist_path else {
            return;
        };
        // 互斥整个"写 tmp → fsync → rename"：不同项目的启停会并发走到这里，
        // 两个任务交错写同一 tmp 文件时，rename 可能提交被后者截断的半档
        let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (projects, runtime) = {
            let map = self.services.lock().unwrap_or_else(|e| e.into_inner());
            let order = self.order.lock().unwrap_or_else(|e| e.into_inner());
            let mut projects = Vec::with_capacity(order.len());
            let mut runtime = HashMap::new();
            for id in order.iter() {
                let Some(m) = map.get(id) else { continue };
                projects.push(m.config.lock().unwrap_or_else(|e| e.into_inner()).clone());
                // 认领线索从活进程派生（单一事实源）：任何 persist 天然反映
                // 最新 pgid——自动重启换组、接管、启停都无需另行记账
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
        // 序列化失败保持旧文件不动；临时文件 fsync 后再改名——断电不留空档，
        // rename 原子性保证读端永远看到完整旧档或完整新档
        if let Ok(json) = serde_json::to_string_pretty(&store)
            && let Ok(mut f) = std::fs::File::create(&tmp)
            && f.write_all(json.as_bytes()).is_ok()
            && f.sync_all().is_ok()
            && std::fs::rename(&tmp, path).is_ok()
        {
            let _ = std::fs::File::open(path).and_then(|f| f.sync_all());
        }
    }

    /// 认领幸存进程：上次运行拉起、应用退出后仍存活的进程组，核实身份后以
    /// Running 态接管——启停、端口探测、资源采样走同一 pgid，全部继续可用。
    /// 身份核验 = 进程组存活 且 任一成员工作目录与项目路径吻合（防 pid 复用误认）。
    /// 同步实现：load 在壳层 setup（无 async 运行时）里调用；lsof 次数 = 候选线索数。
    /// runtime_hints 仅供 load 期决策，运行期线索一律从活进程派生（见 persist）。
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
                continue; // 项目已删：不接管
            };
            if !matches!(
                m.current_state().status,
                ServiceStatus::Stopped | ServiceStatus::Error
            ) {
                continue; // 防御：已在运行的不碰
            }
            if !crate::service::group_alive(hint.pgid) {
                continue; // 进程组已消亡：线索过期
            }
            let path = m
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .path
                .clone();
            if !group_cwd_matches(hint.pgid, &path) {
                continue; // 存活但目录不吻合：pid 复用或他人的组
            }
            *m.running_pg.lock().unwrap_or_else(|e| e.into_inner()) = Some(hint.pgid);
            m.adopted.store(true, Ordering::SeqCst);
            let mut st = m.build_state(ServiceStatus::Running, Some(hint.pgid), None, None, None);
            // 保留真实启动时刻：接管不是新启动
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
        // 无条件落盘一次：派生逻辑把死线索/已删项目的 runtime 段天然刷掉
        self.persist();
        adopted
    }

    /// 接管看门狗：宿主在 async 运行时里拉起（GUI 壳 setup 后 spawn）。
    /// 周期做两件事：① 被接管进程自行消亡 → 按原生 waiter 语义落 Error，
    /// 并依据 RestartPolicy 重启（NoTerm 重启前后行为一致）；② 派生认领
    /// 线索（pgid 快照）有变化即落盘——自动重启换组等最多 2s 内入档。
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
                continue; // 已由 stop/看门狗落过终态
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
                continue; // stop_service 在途，由它代发终态
            }
            // 意外消亡：对齐原生 waiter 的连崩预算与重启资格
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
            // 状态侧只出码（文案前端渲染）；中文人话留给时间线事件详情
            let fail_reason = if gave_up {
                Some(FailReason::CrashLoop { attempts: streak })
            } else {
                Some(FailReason::UnexpectedExit)
            };
            let timeline_detail = if gave_up {
                Some(format!("连续快速崩溃 {streak} 次，已停止自动重启"))
            } else {
                Some("进程意外退出（接管会话）".to_string())
            };
            crate::service::publish(
                &self.events_tx,
                m,
                m.build_state(ServiceStatus::Error, None, None, None, fail_reason),
            );
            // 接管会话的崩溃：run_metrics_watch 对 adopted 终态让位（无法区分
            // 用户停止），由这里以引擎身份记录
            self.record_event(
                &id,
                Actor::System,
                "crash",
                timeline_detail.map(|msg| short_detail(&msg)),
            );
            if !eligible || gave_up {
                continue;
            }
            // 在同一个操作锁内核验代次并启动，人工启停或删除会取消旧任务。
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

        // 派生线索快照变化即落盘（换组、接管、启停都会改变快照）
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

/// stop 的自由函数版本：拿到 Arc<Managed> 就能停（remove 时条目已从表中摘除仍可停）
async fn stop_inner(
    events_tx: &broadcast::Sender<ServiceEvent>,
    m: Arc<Managed>,
    grace: Duration,
) -> EngineResult<crate::types::ServiceState> {
    let _g = m.op.lock().await;
    stop_service(events_tx, &m, grace).await
}

/// 调用方自带的 id 约束：日志文件名（logs/<id>.log）与 URL 路径段都由它拼成，
/// 限定字母/数字/下划线/连字符且 ≤64 字符，杜绝路径逃逸与路由歧义
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// 动态事件的详情字段截断：时间线是概览不是日志，超长内容去详情日志里看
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

/// 进程组内任一成员的工作目录是否与项目路径吻合（接管身份核验）。
/// spawn 时以项目路径为 cwd 启动，目录即身份；lsof 无匹配时返回 false。
fn group_cwd_matches(pgid: u32, path: &str) -> bool {
    let Ok(out) = std::process::Command::new(crate::service::lsof_path())
        .args(["-a", "-nP", "-w", &format!("-g{pgid}"), "-d", "cwd", "-Fn"])
        .output()
    else {
        return false;
    };
    // lsof 报告解析符号链接后的真实路径（如 /tmp → /private/tmp），配置路径同样先规范化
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
        panic!("等待状态超时");
    }

    /// 网络故障病因码：限流/DNS 污染/解析失败的高置信形状给可行动提示；
    /// 普通失败不误报
    #[test]
    fn network_failure_hint_matches_known_shapes() {
        // opencode upgrade 的真实报错（GitHub API 403 限流）
        assert_eq!(
            network_failure_hint(
                "Error: Unexpected error\nStatusCode: non 2xx status code (403 GET https://api.github.com/repos/anomalyco/opencode/releases/latest)"
            ),
            Some("github_rate_limit")
        );
        // DNS 污染：连到 127.0.0.1 被拒（Go/curl 两方言）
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
        // 域名解析失败（curl / Go 两方言）
        assert_eq!(
            network_failure_hint("curl: (6) Could not resolve host: api.github.com"),
            Some("resolve_failed")
        );
        assert_eq!(
            network_failure_hint("dial tcp: lookup api.github.com: no such host"),
            Some("resolve_failed")
        );
        // 普通失败：不误报（提示错误的原因比没有提示更伤信任）
        assert!(network_failure_hint("error: command not found: foo").is_none());
        assert!(network_failure_hint("npm ERR! code ELIFECYCLE").is_none());
        // 只有 403 没有域名字样：不足以断言限流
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
        let _ = engine.stop("p3", Actor::Gui).await; // NotRunning：空操作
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
        assert!(!detail.processes.is_empty(), "进程树应至少含领头进程");
        assert_eq!(detail.processes[0].depth, 0);

        // 停止后：采样环保留（排查价值），进程树按"运行中才返回"清空
        engine.stop("p4", Actor::Gui).await.unwrap();
        let detail = engine.live_detail("p4").unwrap();
        assert_eq!(detail.metrics.len(), 1);
        assert!(detail.processes.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_tick_records_refused_connection() {
        let engine = Engine::new(None);
        let mut c = cfg("p5", "sleep 30");
        c.url = Some("http://127.0.0.1:9".into()); // discard 端口：必然拒连
        engine.add_project(c).await.unwrap();
        engine.start("p5", Actor::Gui).await.unwrap();
        wait_status(&engine, "p5", |s| s == ServiceStatus::Running).await;
        // no_proxy：拒连语义依赖「本地端口无人监听」；开发者 shell 常带
        // http_proxy，环境代理会把拒连变成 502 响应，status 断言随之翻车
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

        // 自然退出：waiter 发布 Stopped，audit_state_change 记 exit 0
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

        // spawn 失败：start 动作自带失败详情，crash 按 fail_reason 抑制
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

    /// 动作输出留档与流式广播：多行输出的自定义检查命令 → 留档含全部输出、
    /// running 落 false、订阅端按序收到 begin/块/end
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
        assert!(out.contains("l1"), "命令结果照旧返回：{out}");

        let log = engine.cli_action_log(&key).expect("动作输出留档在");
        assert_eq!(log.kind, "check");
        assert!(!log.running, "结束后 running=false");
        assert_eq!(log.ok, Some(true), "成功结局入档");
        assert!(
            log.text.contains("l1") && log.text.contains("l2"),
            "留档含全部输出"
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
        assert!(saw_begin, "begin 事件（running=true 空文本）");
        assert!(saw_chunk, "输出块事件");
        assert!(saw_end, "end 事件（running=false）");

        // 失败分支：非零退出 → ok=Some(false)（失败卡长驻的依据）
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
        assert_eq!(err.code, "command_exit_code", "实际：{err:?}");
        assert!(
            err.detail.contains("exit code 3"),
            "退出码进错误细节：{err:?}"
        );
        let log = engine.cli_action_log(&key).expect("失败也留档");
        assert_eq!(log.ok, Some(false));
        assert!(!log.running);
        assert!(log.text.contains("boom"), "stderr 输出进尾巴");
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

        // 未配置 → 人话报错
        let err = engine
            .clone()
            .run_cli_user_command(key, true)
            .await
            .unwrap_err();
        assert_eq!(err.code, "user_command_not_configured");

        // 配置检查命令（输出最新版）→ latest 写入、状态翻为有新版本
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

        // 升级命令：执行成功（sidecar 取证）+ 触发重扫（重扫会清掉 demo 之外的
        // 真机扫描结果，但 demo/本工具是 demo 键？不是——本工具非 demo 键，
        // 会被真机扫描合并；这里只断言命令执行与不报错）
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
        assert!(marker.exists(), "升级命令确实执行了");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cli_action_rejects_unknown_key_and_packageless_tool() {
        let engine = std::sync::Arc::new(Engine::new(None));
        // 未知身份键：不执行任何命令，人话报错
        let err = engine
            .clone()
            .run_cli_action("nope", CliAction::Update)
            .await
            .unwrap_err();
        assert_eq!(err.code, "tool_not_found");
        // Agent 上报存根（source=unknown、无包名）：没有包语义，拒绝
        engine.report_cli_install("foo", None, Some("0.1.0"), "T");
        let key = crate::cli::scan::stub_key("foo", None);
        let err = engine
            .clone()
            .run_cli_action(&key, CliAction::Uninstall)
            .await
            .unwrap_err();
        assert_eq!(err.code, "no_package_semantics", "实际：{err:?}");
    }

    /// 缺失态条目的动作面（0.9.1 ④）：cli_missing 的条目不提供 Update /
    /// Uninstall——人话拒绝且不进场（不登记动作、不起子进程）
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
            assert_eq!(err.code, code, "实际：{err:?}");
        }
        assert!(
            engine.cli_active_actions().is_empty(),
            "拒绝路径不得登记动作"
        );
    }

    /// 同源串行队列（0.9.1 ① 行为命题）：npm 系两动作（Npm/Pnpm 同族）必
    /// 须串行——执行窗口无重叠（start/end 各自成对落 marker），且排队者的
    /// begin 日志在前者 end 之后才发（排队不发假开始）
    #[tokio::test]
    async fn cli_action_same_lane_serializes_execution() {
        let engine = std::sync::Arc::new(Engine::new(None));
        // 预热 PATH 缓存：shell 首探最多 8s，不能算进时序断言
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
        assert!(ra.1.is_ok(), "A 执行成功：{:?}", ra.1);
        assert!(rb.1.is_ok(), "B 执行成功：{:?}", rb.1);
        // 串行下界：两个 0.5s 动作合计 ≥ 1s（留 50ms 调度余量）
        assert!(
            elapsed >= Duration::from_millis(950),
            "同族动作必须串行：{elapsed:?}"
        );
        let order: Vec<String> = std::fs::read_to_string(&marker)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert!(
            order == vec!["A-start", "A-end", "B-start", "B-end"]
                || order == vec!["B-start", "B-end", "A-start", "A-end"],
            "执行窗口无重叠（start/end 成对相邻）：{order:?}"
        );

        // begin 事件在实际启动时才发：后跑者的 begin 必须晚于先跑者的 end
        //（chunk 事件 running=true 但带文本，过滤掉）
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
        assert_eq!(seq.len(), 4, "两个动作各一对 begin/end：{seq:?}");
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
            "排队者的 begin 在前者 end 之后：{seq:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同源串行队列（0.9.1 ① 行为命题）：npm 与 brew 不共享目录族——两动作
    /// 必须能并行（总时长远小于串行下界）
    #[tokio::test]
    async fn cli_action_cross_lane_runs_in_parallel() {
        let engine = std::sync::Arc::new(Engine::new(None));
        let _ = crate::shellenv::shell_path().await;
        let cmd = crate::cli::action::ActionCommand {
            program: "/bin/sleep".into(),
            args: vec!["0.8".into()],
        };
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
        // 并行上界：两个 0.8s 动作并行 ≈ 0.9s；误串行则 ≥ 1.6s
        assert!(
            elapsed < Duration::from_millis(1400),
            "跨族动作不应互相阻塞（串行下界 1.6s）：{elapsed:?}"
        );
    }

    /// 同源串行队列（0.9.1 ① 行为命题）：前序动作非零退出不阻塞队列——
    /// 槽位照常释放，排队动作照常执行且成功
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
        let err = ra.1.expect_err("A 应失败");
        assert_eq!(err.code, "command_exit_code", "实际：{err:?}");
        assert!(
            err.detail.contains("exit code 3"),
            "退出码进错误细节：{err:?}"
        );
        assert!(rb.1.is_ok(), "B 在 A 失败后照常执行：{:?}", rb.1);
        // B 排队等 A 的槽（A 持槽 0.6s）再跑 0.3s；不排队则 ≈ 0.6s 就收场
        assert!(
            elapsed >= Duration::from_millis(750),
            "失败释放槽位、后续排队执行：{elapsed:?}"
        );
        // 留档结局各自入档：A 失败长驻、B 成功
        assert_eq!(engine.cli_action_log("npm:a").unwrap().ok, Some(false));
        assert_eq!(engine.cli_action_log("bun:b").unwrap().ok, Some(true));
    }

    /// 同源串行队列（0.9.1 ① 行为命题）：排队中的动作仍算"动作在途"——
    /// 同族前序动作占着队时，已登记（run_cli_action 的请求时刻登记语义）
    /// 并在排队的动作，其条目不被并发重扫的消失保护清除；队列排干、登记
    /// 清掉后（run_cli_action 收尾时序）下一轮照常清理
    #[tokio::test]
    async fn queued_action_is_kept_by_scan_disappear_guard() {
        let engine = std::sync::Arc::new(Engine::new(None));
        let _ = crate::shellenv::shell_path().await;
        // 两个 npm 族条目，路径都不在盘上（reify 间隙形态——只有"动作在途"
        // 这条防线能救）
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
        // 请求时刻登记（与 run_cli_action 相同时序：先登记再排队）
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
        // A 占住 npm 队；B（pnpm 同族）排队等待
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
        // A 已占队、B 挂在队列上时来一轮空扫（条目路径都不在盘）
        tokio::time::sleep(Duration::from_millis(200)).await;
        engine.cli.apply_scan(HashMap::new());
        let snap = engine.cli_snapshot();
        let keys: Vec<&str> = snap.tools.iter().map(|e| e.tool.key.as_str()).collect();
        assert!(
            keys.contains(&"npm:@b:b"),
            "排队中的条目受消失保护：{keys:?}"
        );
        assert!(
            keys.contains(&"npm:@a:a"),
            "执行中的条目同样受保护：{keys:?}"
        );

        // 队列排干 + 登记清掉（run_cli_action 收尾时序）→ 下一轮照常清理
        let (ra, rb) = (a_task.await.unwrap(), b_task.await.unwrap());
        assert!(
            ra.1.is_ok() && rb.1.is_ok(),
            "A/B 都应成功：A={:?} B={:?}",
            ra.1,
            rb.1
        );
        engine.cli.active_actions.remove("npm:@a:a");
        engine.cli.active_actions.remove("npm:@b:b");
        engine.cli.apply_scan(HashMap::new());
        assert!(
            engine.cli_snapshot().tools.is_empty(),
            "动作结束且路径不在盘 → 照常清理"
        );
    }

    /// 删除独立工具（P1 循环 C）资格闸门——纯逻辑，不触 osascript/Finder，
    /// 任何环境常跑：有包名（归包管理器卸载）、其它来源（各有归属）、无路径
    /// （pending 存根形状）一律人话拒绝，文件分毫不动。命令构造/拒绝形状与
    /// 资格矩阵的纯函数测试另见 action.rs（trash_command_* / removable_*）。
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
            // 有包名（包管理器可退的形状）→ 拒绝并引导走卸载
            (
                "g1".to_string(),
                mk_remove_tool(
                    "g1",
                    crate::cli::CliSource::Standalone,
                    Some("pkg"),
                    &bin_path,
                ),
            ),
            // 其它来源各有归属 → 拒绝
            (
                "g2".to_string(),
                mk_remove_tool("g2", crate::cli::CliSource::Homebrew, None, &bin_path),
            ),
            // 无路径（pending 存根形状）→ 拒绝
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
            "有包名的要引导走卸载：{err:?}"
        );
        let err = engine
            .clone()
            .run_cli_action("g2", CliAction::Remove)
            .await
            .unwrap_err();
        assert_eq!(err.code, "remove_not_allowed", "brew 工具不可删：{err:?}");
        let err = engine
            .clone()
            .run_cli_action("g3", CliAction::Remove)
            .await
            .unwrap_err();
        assert_eq!(err.code, "remove_no_path", "无路径拒绝：{err:?}");
        assert!(bin.exists(), "拒绝路径上文件绝不能被动");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 删除独立工具（P1 循环 C）成功路径 + 失败留档：真跑 Finder 废纸篓
    /// （osascript 请 Finder 把文件移入 Trash，可在废纸篓恢复）——需要**可
    /// 交互 GUI 会话**。GitHub macOS runner 的步骤进程在 Aqua 会话之外，
    /// `tell application "Finder"` 挂到超时（actions/runner-images#553 与
    /// #7531 在案）——CI 翻红的根因。
    /// 门控选显式 opt-in 环境变量而非探测 Aqua 会话：可用探测手段
    /// （osascript/AppleScript 本身、launchctl 查询）在无头环境里正是那个
    /// 不可靠的通道，误判只会引入新的偶发；env 是确定性的——本地跑加
    /// `NOTERM_TEST_FINDER=1`（如 `NOTERM_TEST_FINDER=1 cargo test -p
    /// noterm-engine cli_remove`），CI 不设即跳过并打印理由。不依赖
    /// Finder 的资格/形状矩阵测试常跑（上方闸门测试 + action.rs 纯函数）。
    #[tokio::test]
    async fn cli_remove_trashes_via_finder_end_to_end() {
        if std::env::var("NOTERM_TEST_FINDER").is_err() {
            eprintln!(
                "skipped: NOTERM_TEST_FINDER 未设置（真跑 Finder 的删除测试需要可交互 \
                 GUI 会话，CI runner 的步骤进程在 Aqua 外必挂——actions/runner-images\
                 #7531）。本地复现：NOTERM_TEST_FINDER=1 cargo test -p noterm-engine \
                 cli_remove"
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
        // 合法目标：standalone、无包名、有绝对路径
        engine.cli.apply_scan(HashMap::from([(
            "ok1".to_string(),
            mk_remove_tool("ok1", crate::cli::CliSource::Standalone, None, &bin_path),
        )]));

        // 人工层配置先写上：删除后要保留（重装回来配置还在）
        engine.cli_set_user(
            "ok1",
            crate::cli::CliUserPatch {
                note: Some("删了也会回来".into()),
                ..Default::default()
            },
        );

        let mut rx = engine.subscribe_cli_logs();
        engine
            .clone()
            .run_cli_action("ok1", CliAction::Remove)
            .await
            .expect("合法目标删除成功");
        // 文件离开原位（Finder 移入 Trash——真跑，不移就红）
        assert!(!bin.exists(), "二进制应已移入废纸篓");
        // 清单即时移除（不等重扫）
        assert!(
            !engine
                .cli_snapshot()
                .tools
                .iter()
                .any(|e| e.tool.key == "ok1"),
            "条目随删除移除"
        );
        // 动作留档：kind=remove 的 begin/end 广播成对；成功路径上条目与
        // 留档一并清（内存驻留不该比工具活得久——失败卡只在失败时长驻，
        // 见下方失败分支）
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
        assert!(saw_begin && saw_end, "remove 动作广播 begin/end");
        assert!(
            engine.cli_action_log("ok1").is_none(),
            "成功后留档随条目清（失败卡语义只在失败时长驻）"
        );

        // 失败分支：路径合法但文件不存在 → osascript 非零退出 → 人话报错、
        // 失败留档长驻（kind=remove、ok=false）、条目与文件都不被动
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
        assert_eq!(err.code, "trash_failed", "失败人话报错：{err:?}");
        let log = engine.cli_action_log("bad1").expect("失败留档长驻");
        assert_eq!(log.kind, "remove");
        assert_eq!(log.ok, Some(false));
        assert!(
            engine
                .cli_snapshot()
                .tools
                .iter()
                .any(|e| e.tool.key == "bad1"),
            "失败路径条目不动"
        );

        // 人工层保留：重扫（删除收尾已跑过）后同键重植条目，note 仍在
        engine.cli.apply_scan(HashMap::from([(
            "ok1".to_string(),
            mk_remove_tool("ok1", crate::cli::CliSource::Standalone, None, &bin_path),
        )]));
        let snap = engine.cli_snapshot();
        let e = snap.tools.iter().find(|e| e.tool.key == "ok1").unwrap();
        assert_eq!(e.note.as_deref(), Some("删了也会回来"), "人工层跨删除保留");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 删除测试的条目底板（mk_remove_tool）：两个删除测试共用的 CliTool 构造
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

    /// CliTool 测试底板：全空字段的默认形态（个别测试按需覆盖字段）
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

    /// 升级后的即时版本回填（真机 dws 反馈）：二进制已被升级命令改写时，
    /// refresh_cli_version_now 单探这一个 bin 就地把状态从"有新版本"翻成
    /// "已是最新"——不等数秒的全量重扫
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
            "八件套：gh/claude/ffmpeg/rg/dws + codex + kimi/dsh"
        );
        let statuses: Vec<_> = snap.tools.iter().map(|e| e.status).collect();
        assert!(statuses.contains(&Some(crate::cli::CliStatus::UpdateAvailable)));
        assert!(statuses.contains(&Some(crate::cli::CliStatus::UpToDate)));
        assert!(statuses.contains(&Some(crate::cli::CliStatus::NotChecked)));
        // 多 bin 包聚合形态（命令卡数据源）
        let ffmpeg = snap.tools.iter().find(|e| e.tool.name == "ffmpeg").unwrap();
        assert!(ffmpeg.tool.bins.as_deref().is_some_and(|b| b.len() == 3));
        // 全部条目都以 demo: 键持有（apply_scan 保留依据）
        assert!(snap.tools.iter().all(|e| e.tool.key.starts_with("demo:")));

        // Agents 域演示形态：四个名录命中（claude/codex/kimi/dsh）——依赖
        // 嗅探已按 2026-09-29 裁定删除，识别不再有第三形态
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
        // P1 Agent 元数据演示：codex 带登录态 + MCP 挂载名单（含 noterm
        // 自举形态——前端「已接入 NoTerm」徽标的数据源）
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
        // 2026-09-28 扩充形态：kimi 走 scoped 包名（@moonshot-ai/kimi-code）、
        // dsh 走裸 bin（Standalone 无包名）
        let kimi = by_name("kimi");
        assert_eq!(kimi.tool.agent_confidence, Some(AgentConfidence::Known));
        assert_eq!(kimi.tool.package.as_deref(), Some("@moonshot-ai/kimi-code"));
        let dsh = by_name("dsh");
        assert_eq!(dsh.tool.agent_confidence, Some(AgentConfidence::Known));
        assert_eq!(dsh.tool.package, None);
        // 反向索引数据在位：gh 归因 Claude Code、dws 归因 Codex（上报名互含
        // 匹配的前端查询侧呈现）；dws 带独立安装的文件大小与未签名结论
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
        // registry 元数据演示（详情简介行/License 行）
        assert!(by_name("gh").tool.description.is_some());
        assert_eq!(by_name("gh").tool.license.as_deref(), Some("MIT"));
    }

    /// 启动净化（2026-09-28 真机反馈）：无 env 会话必须能清掉带 env 会话
    /// 烙进档的演示条目；env 在时 seed 行为不变（上方九件套断言即回归锁）
    #[test]
    fn purge_cli_demo_clears_seed_entries_idempotently() {
        let engine = Engine::new(None);
        engine.seed_cli_demo();
        assert_eq!(engine.cli_snapshot().tools.len(), 8);
        assert!(engine.purge_cli_demo());
        assert!(
            engine.cli_snapshot().tools.is_empty(),
            "净化后清单里没有任何 demo 条目"
        );
        // 幂等：重复净化无条目可清（返回 false）
        assert!(!engine.purge_cli_demo());
        assert!(engine.cli_snapshot().tools.is_empty());
    }
}
