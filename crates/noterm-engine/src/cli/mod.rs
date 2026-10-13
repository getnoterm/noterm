//! CLI 工具清单域：类型、状态容器与事件。
//!
//! 与项目域（`crate::types`）严格分域：CLI 是"安装进环境的工具"，没有
//! 启动命令/访问入口语义，不进 `ProjectConfig`/`PersistedStore`。
//! 数据分两层落盘：
//! - `cli-cache.json`：扫描事实（清单/来源/版本/时间戳/自动归因），可全量重建；
//! - `cli-user.json`：人工层（备注/归因修正/忽略/置顶），身份键索引、永不重建。
//!
//! 铁律（见知识库《CLI管理-架构设计.md》）：
//! - 状态权威源唯一：本模块的快照是 GUI/HTTP/MCP 三路消费者的同一份数据；
//! - 网络只在边缘：最新版本查询由 server 拉回后经 [`CliState::set_latest`]
//!   "告知"本模块，引擎自己不发请求；
//! - 归因置信度只升不降：Manual > Agent > Inferred > Unknown。

pub mod action;
pub mod agent;
pub mod agent_meta;
pub mod attribution;
pub mod dep_index;
pub mod scan;
pub mod status;
pub mod store;

pub use agent::{AgentConfidence, CliKind};
pub use attribution::Evidence;
pub use status::{CliStatus, compare_version};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// 工具的安装来源（扫描归因；serde snake_case，新增来源 additive）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliSource {
    Homebrew,
    Npm,
    /// pnpm 全局（`pnpm add -g`；pnpm v7+ 落在 PNPM_HOME，bin 是指向
    /// global/.pnpm 虚拟存储的软链）
    Pnpm,
    /// bun 全局（`bun add -g`；bins 在 ~/.bun/bin，包在 ~/.bun/install/global）
    Bun,
    Cargo,
    Pipx,
    Go,
    /// npx 缓存里的包（~/.npm/_npx；不在 PATH 上，版本事实在缓存 package.json）
    Npx,
    /// 独立二进制 / 官方安装脚本落下、不属于任何已知包管理器
    Standalone,
    Unknown,
}

impl CliSource {
    /// 身份键与 UI 短标签用的稳定短名
    pub fn tag(self) -> &'static str {
        match self {
            Self::Homebrew => "brew",
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Bun => "bun",
            Self::Cargo => "cargo",
            Self::Pipx => "pipx",
            Self::Go => "go",
            Self::Npx => "npx",
            Self::Standalone => "bin",
            Self::Unknown => "unknown",
        }
    }
}

/// git 托管平台（最新版本查询的 host 分派；`Git` = 任意 git 主机的兜底）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHostKind {
    GitHub,
    Cnb,
    /// 任意 git 主机：走 `git ls-remote --tags` 通用兜底（对任何 host 都生效）
    Git,
}

/// 最新版本的查询源。**安装来源与版本来源解耦**（架构设计定案）：
/// tapd-cli 是 curl 脚本装的（source=Standalone），但最新版在 CNB 仓库
/// （version_source=GitRepo）；npx 缓存的包查 npm registry；用户在详情页
/// 配置仓库地址即可让无更新源的工具获得版本追踪。
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum VersionSource {
    /// npm registry（npm/pnpm/bun/npx 全适用——同一份注册表）
    NpmRegistry,
    CratesIo,
    /// brew formula API（formulae.brew.sh/api/formula，versions.stable）
    BrewApi,
    /// brew cask API（formulae.brew.sh/api/cask，version 字段）——查询与
    /// 升级命令（--cask）都与 formula 不同，扫描期按 Caskroom 路径认定
    BrewCaskApi,
    /// git 仓库的 releases/tags（curl 直装 / go install 的版本通道）
    GitRepo {
        host: GitHostKind,
        repo: String,
    },
}

/// 从用户输入或安装脚本 URL 解析 git 仓库。
/// 宽松接受：缺 scheme（github.com/o/r）、`.git` 后缀、SSH 形（git@host:o/r）、
/// 深路径里的已知标记截断（cnb 的 `/-/`、github 的 raw/releases/archive 等）。
/// 解析不出（无 host 或无路径）返回 None——不硬猜。
pub fn parse_repo_url(input: &str) -> Option<(GitHostKind, String)> {
    let s = input.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    // SSH 形：git@host:path
    let (host, rest) = if let Some(r) = s.strip_prefix("git@") {
        let (h, p) = r.split_once(':')?;
        (h.to_string(), p.to_string())
    } else {
        // URL 形：剥 scheme（缺 scheme 的裸 host/path 也接受）
        let no_scheme = s
            .strip_prefix("https://")
            .or_else(|| s.strip_prefix("http://"))
            .unwrap_or(s);
        let (h, p) = no_scheme.split_once('/')?;
        (h.to_string(), p.to_string())
    };
    if !host.contains('.') || rest.is_empty() {
        return None;
    }
    let repo = rest.trim_end_matches(".git");
    if repo.is_empty() {
        return None;
    }
    // 深路径截断：遇到仓库路径之后的已知标记即止
    //（cnb.cool/o/r/-/git/raw/…、github.com/o/r/releases/…）
    let mut segments: Vec<&str> = Vec::new();
    for seg in repo.split('/') {
        if seg == "-"
            || matches!(
                seg,
                "releases" | "raw" | "archive" | "tags" | "blob" | "tree"
            )
        {
            break;
        }
        segments.push(seg);
    }
    // raw.githubusercontent.com/o/r/<branch>/…：仓库恒为前两段
    if host == "raw.githubusercontent.com" {
        segments.truncate(2);
    }
    // 仓库路径至少两段（host/<owner>/<repo>）；末段带点像文件（install.sh、
    // tool.tar.gz）——单段"仓库"要么是用户主页要么是落地页脚本，都不回推。
    // 注意只查末段：CNB 的组织名可以带点（tapd.cn/skills/tapd-cli）
    if segments.len() < 2 || segments.last().is_some_and(|s| s.contains('.')) {
        return None;
    }
    let kind = match host.as_str() {
        "github.com" | "raw.githubusercontent.com" | "www.github.com" => GitHostKind::GitHub,
        "cnb.cool" | "www.cnb.cool" | "api.cnb.cool" => GitHostKind::Cnb,
        _ => GitHostKind::Git,
    };
    // 通用 host 的 repo 字段直接存完整 URL（ls-remote 需要；GitHub/Cnb 存
    // owner/path 供 API 拼接）——两种形态由 host kind 区分，消费方按 kind 取
    let repo = match kind {
        GitHostKind::Git => format!("https://{host}/{}", segments.join("/")),
        _ => segments.join("/"),
    };
    Some((kind, repo))
}

/// 安装归因（自动层结果；人工修正存 [`CliUserEntry::attribution`]，快照时覆盖）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    pub kind: AttributionKind,
    /// Agent 上报或人工修正注明的 Agent 名（如 "Claude Code"）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// 证据描述（"brew install gh · 时间吻合" / "npm 日志：非交互安装"），
    /// 仅推断级携带——文案层永不把推断装作事实
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
}

impl Attribution {
    pub fn unknown() -> Self {
        Self {
            kind: AttributionKind::Unknown,
            agent: None,
            evidence: None,
            at_ms: None,
        }
    }

    /// 置信度序：数值越大越可信。合并只允许向上。
    pub(crate) fn rank(&self) -> u8 {
        match self.kind {
            AttributionKind::Manual | AttributionKind::ManualAi => 4,
            AttributionKind::Agent => 3,
            AttributionKind::Inferred => 2,
            AttributionKind::Unknown => 1,
        }
    }
}

impl Default for Attribution {
    fn default() -> Self {
        Self::unknown()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionKind {
    /// 人工修正为"我装的"（终局，任何自动来源不再改写）
    Manual,
    /// 人工修正为"AI 装的"（终局）。独立于 Manual：Agent 名是可选的——
    /// 不留名时也要能表达"是 AI 装的，不知道哪个"，不能回落成"我装的"
    ManualAi,
    /// Agent 经 MCP 上报
    Agent,
    /// 历史/npm 日志等事后取证推断
    Inferred,
    Unknown,
}

/// 人工修正的归因值（cli-user.json 落盘）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualAttribution {
    Mine,
    Ai {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
}

/// 注册表的逐版发布记录（npm registry doc 的 `time` 对象 / crates.io 的
/// `versions` 数组；brew 与 git 源无逐版时间，不产出——不拿安装时间冒充
/// 发布时间）。server 查回后随 [`CliState::set_meta`] 写入工具条目
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionPoint {
    pub version: String,
    /// 发布时间（ISO 8601 字符串原样保存；相对时间由前端计算）
    pub iso_time: String,
}

/// Tools×Projects 依赖索引的工具侧条目（[`CliTool::used_by`] 元素）：
/// **id 是跳转键**（项目配置的稳定身份，改名/同名都不失联），name 只管展示。
/// serde untagged 兼容旧档：P1 循环 B 修复（2026-09-29）前的 cli-cache.json
/// 是纯名字符串数组——载入时进 [`UsedByProject::Name`]（id 未知，跳转按名
/// 兜底解析），下一轮扫描重挂为 [`UsedByProject::Project`] 真身
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UsedByProject {
    /// 现行形态：稳定项目 id + 展示名（dep_index 挂载产物）
    Project { id: String, name: String },
    /// 旧档形态：只有项目名（载入兼容专用，新代码不产出）
    Name(String),
}

impl UsedByProject {
    /// 展示名（跨域跳转行的文案；跳转键用 id，见 [`UsedByProject`]）
    pub fn name(&self) -> &str {
        match self {
            Self::Project { name, .. } => name,
            Self::Name(name) => name,
        }
    }
}

/// 扫描事实（cli-cache.json 的条目；全部可再生，删档重扫即恢复）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliTool {
    /// 身份键：`{来源}:{包名或规范名}:{bin 名}`——不用绝对路径，nvm 切版本后不失联
    pub key: String,
    pub name: String,
    pub path: String,
    pub source: CliSource,
    /// 包管理器里的包名（scoped 包与 bin 名不同：claude ← @anthropic-ai/claude-code）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// 同包提供的其余命令名（PATH 内；主命令是 [`CliTool::name`]，不在此列）。
    /// 一个 formula/包常带多个 bin（ffmpeg → ffmpeg/ffprobe/…），逐 bin 枚举
    /// 会把清单撑爆（真机 136 条、单 ffmpeg 就占几十条）——按包聚合后挂这里。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bins: Option<Vec<String>>,
    /// 本地版本：包管理器元数据优先（brew 链接 / npm 清单 / cargo list），
    /// 元数据缺位的走 `--version` 探测（见 scan.rs 头注释）；缺位 = 版本未知
    pub version: Option<String>,
    /// 注册表最新版（server 查回后写入；None = 未检查）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// 上次最新版检查时间（节流依据：HTTP/agent 触发的批量检查在 TTL 内跳过；
    /// GUI 手动检查不受限）。与 latest 同生共死——保留 latest 的重扫也保留它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at_ms: Option<u64>,
    /// 归因推断出的来源仓库（curl|sh 安装命令里的 URL；自动层证据，可被
    /// 人工层 repo_url 覆盖）。有了它，独立安装的工具也能查 GitHost 最新版
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// 归因捕获的安装命令原文（curl … | sh）：仓库类工具的"复制式升级"
    /// 建议（重跑安装脚本即升级；不让 GUI 代跑远程脚本——安全边界）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_cmd: Option<String>,
    /// APFS birthtime（安装时间的最佳近似）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at_ms: Option<u64>,
    /// Homebrew cask（Caskroom 软链认定）：版本查询走 cask API、升级/卸载
    /// 命令带 `--cask`。cask 不参与 formula 依赖树（不会被依赖带入），
    /// 扫描全收、无需回执过滤
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cask: bool,
    /// Agent 识别置信度（扫描管线产出：只认内置名录 Known；人工层 kind 在
    /// 快照合并时终局覆盖为 Manual / None）。None = 不是 Agent。识别器见
    /// `agent` 模块（纯函数，只在扫描跑；依赖嗅探已按 2026-09-29 裁定删除）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_confidence: Option<AgentConfidence>,
    /// 独立安装工具（无包管理器元数据）的文件大小（字节；discover 的
    /// fs metadata 顺手取）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<u64>,
    /// 独立安装工具的代码签名（`codesign -dv` 查询；None = 不可判定/未探，
    /// 不渲染）。Some(true) = 带证书链签名；Some(false) = 未签名/ad-hoc
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_signed: Option<bool>,
    /// Agent 登录态（`agent_meta` 家目录配置探测）：Some(true/false) =
    /// 已探得（已登录/未登录）；None = 未适配或配置文件缺失（凭据可能在
    /// Keychain 等——未知留尊严，不猜）。**每轮扫描直接覆盖**（登录态会
    /// 轮换，与 code_signed 的保旧语义相反）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_state: Option<bool>,
    /// Agent 挂载的 MCP server 名单（配置文件 mcpServers/mcp_servers 的键
    /// 名）：Some(vec![]) = 读了配置但没有挂载（诚实空态）；None = 未适配
    /// 或无配置文件。名单含 "noterm" = 该 Agent 已接入 NoTerm（自举通道，
    /// 我们自己的 MCP server——权威数据点，前端据此出徽标）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<String>>,
    /// 注册表简介（server 查回后经 [`CliState::set_meta`] 写入；None = 未查到，
    /// 扫描不触碰——网络只在边缘）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 注册表许可证（同 description）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// 注册表版本历史（server 查回后经 [`CliState::set_meta`] 写入，**检查时
    /// 覆盖**——与 latest 同批同 TTL：查询失败缺席保旧、404 与"源无逐版时间"
    /// 都归 None。扫描不产出此字段（apply_scan 保旧，同 description）。
    /// brew / git 源恒 None——前端不渲染区块（诚实降级）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_history: Option<Vec<VersionPoint>>,
    /// 使用该工具（作为项目依赖）的已登记项目（Tools×Projects 依赖索引，
    /// 见 dep_index.rs）：每轮扫描由引擎在 apply_scan 前挂在 fresh 上重算
    /// **整轮覆盖**（与 agent_meta 同语义非保旧——项目增删改后走下一轮扫描，
    /// MVP 不做实时）。None = 没有已登记项目使用它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<Vec<UsedByProject>>,
    /// 名录 Agent 缺失态（0.9.1 ④）：家目录配置证据在场（适配器能读到
    /// 配置文件）但二进制已不在——CLI 没了但配置还在，条目保留在清单里
    /// 并打此标记。true = 缺失态（不提供 Update/Uninstall 动作）；二进制
    /// 重新出现时 fresh 条目正常覆盖、标记自然清除。扫描管线恒产出 false
    ///（该字段只在 apply_scan 的缺失支路写入），serde default 保证旧档兼容
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cli_missing: bool,
    #[serde(default)]
    pub attribution: Attribution,
}

/// 人工层条目（cli-user.json；只有"人"能写，无 HTTP/MCP 写入口）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliUserEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<ManualAttribution>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// 自定义检查命令（如 `tapd-cli self check`）：无更新源工具的版本比对通道，
    /// 输出里的版本号经解析写入 latest 驱动状态机
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_cmd: Option<String>,
    /// 自定义升级命令（如 `tapd-cli self update`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_cmd: Option<String>,
    /// 人工确认的版本来源仓库（github.com/o/r / cnb.cool/o/r 等，可缺 scheme）：
    /// 覆盖自动层推断，让独立安装的工具接上 GitHost 版本追踪
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    /// 人工层条目类别（Agent 识别兜底）：None = 跟随自动识别（扫描管线的
    /// 内置名录）；Some 为终局，快照合并时覆盖 agent_confidence 且不被
    /// 扫描改写（对齐归因 Manual 的只升不降语义）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CliKind>,
}

/// 人工层写补丁（经 Tauri 命令进来；None = 该字段不改动）。
/// 协议注意（serde double-option 陷阱）：IPC 上 `{"note": null}` 反序列化为
/// 外层 None（=不改动），`Some(None)` 根本无法经 JSON 表达——因此"清除"用
/// 显式语义：note 传空串 = 清除；归因清除走独立的 `clear_attribution`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliUserPatch {
    /// Some(空串) = 清除备注；Some(非空) = 设定
    pub note: Option<String>,
    /// Some(m) = 设定人工归因（清除用 clear_attribution）
    pub attribution: Option<ManualAttribution>,
    /// Some(true) = 清除人工归因（回退自动层）
    pub clear_attribution: Option<bool>,
    /// 自定义检查/升级命令；空串 = 清除
    pub check_cmd: Option<String>,
    pub update_cmd: Option<String>,
    /// 版本来源仓库；空串 = 清除（回退自动层推断）
    pub repo_url: Option<String>,
    /// 人工 Agent 标记（agent = 是 Agent / tool = 普通工具；清除走 clear_kind）
    pub kind: Option<CliKind>,
    /// Some(true) = 清除人工 Agent 标记（回退自动识别）
    pub clear_kind: Option<bool>,
    pub ignored: Option<bool>,
    pub pinned: Option<bool>,
}

/// 快照条目：扫描事实 + 人工层合并（note/pinned/人工归因）+ 状态计算。
/// 消费者拿到即用，不再自算状态、不再查人工层。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CliEntry {
    pub tool: CliTool,
    /// 状态只对"有更新源"的工具存在；版本来源与安装来源解耦后，配置了
    /// 仓库地址的独立工具同样可查（GitHost）。None = 不显示徽章
    pub status: Option<CliStatus>,
    /// 是否有更新源可查（注册表或 git 仓库；引擎单点判定，前端据此显隐
    /// 检查类控件与自定义命令配置行）
    pub checkable: bool,
    /// 生效的版本查询源（引擎单点解析，优先级见 `status::version_source`：
    /// 人工 repo > 安装通道注册表 > 名录 npm 身份 > 自动 repo 兜底）。
    /// server 据此分组发查询——不再自己按 CliSource 猜，GUI 可忽略
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_source: Option<VersionSource>,
    /// 该查询源的 ident（注册表包名 / "owner/repo"；NpmRegistry 时为
    /// package，standalone Agent 回填名录 npm 身份）。与 version_source
    /// 同批解析，server 的分组键
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ident: Option<String>,
    /// 生效的版本来源仓库（人工层 repo_url > 自动层 repository；None = 未认定）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    /// 人工层备注（None = 未写）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 人工层置顶
    pub pinned: bool,
    /// 人工层自定义命令（None = 未配置）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_cmd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_cmd: Option<String>,
    /// 人工层 Agent 标记（None = 自动识别；Some 时 agent_confidence 为终局值）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<CliKind>,
}

/// server 查回的注册表元数据（`Engine::set_cli_meta` 的写入值，per-key）。
/// latest 三态语义与 [`CliState::set_latest`] 一致：`Some(v)` = 查到；
/// `None` = 确认不存在（404 等明确否定，覆盖为"未检查"）。description /
/// license 的 None = 本次未拿到（失败/字段缺失）——**保旧值**，不用空值
/// 抹掉已知的简介。history 与 latest 同批**覆盖**：查到即写、404 归 None
/// （版本历史是查询产物而非独立事实，跟 latest 走同一真相源）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliRegistryMeta {
    pub latest: Option<String>,
    pub description: Option<String>,
    pub license: Option<String>,
    pub history: Option<Vec<VersionPoint>>,
}

/// Tools×Projects 依赖索引的项目侧视图（快照携带，前端项目详情「本地工具」
/// 区块的数据源）。每轮扫描重算（dep_index.rs）；项目增删改后的更新走
/// 下一轮扫描——MVP 不做实时
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectLocalTools {
    pub project_id: String,
    pub project_name: String,
    /// 该项目依赖里命中全局清单的工具：(身份键, 显示名)，名称序
    pub tools: Vec<(String, String)>,
}

/// 全量快照（清单域小，事件后整拉即可，不做增量协议）
#[derive(Debug, Clone, Serialize)]
pub struct CliSnapshot {
    pub tools: Vec<CliEntry>,
    pub seq: u64,
    /// 扫描是否进行中（UI 的 loading 态：清单空 + 扫描中 ≠ 空结果）
    pub scanning: bool,
    /// 进行中的动作（key → 动作；UI 局部 spinner 与禁用态依据，二期）
    pub running_actions: HashMap<String, action::CliAction>,
    /// Tools×Projects 依赖索引的项目侧视图（每轮扫描重算；见 ProjectLocalTools）
    pub project_tools: Vec<ProjectLocalTools>,
}

/// 清单变更事件：载荷只有 seq，消费方收到后拉全量快照
#[derive(Debug, Clone, Copy, Serialize)]
pub struct CliEvent {
    pub seq: u64,
}

/// CLI 域状态容器（Engine 组合持有；自身线程安全）
/// 单工具最近一次动作的输出留档（2026-10-05 起落盘：终态写入
/// cli-action-logs.json，重启可回看——内存留档重启即弃，opencode 排查
/// 时报障无案可查是直接教训；文本已按 ACTION_LOG_CAP 封顶，体量有界）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CliActionLog {
    /// 动作种类：check / update / uninstall
    pub kind: String,
    /// 仍在执行（前端尾巴卡的活动态依据）
    pub running: bool,
    /// 结局（None = 进行中；Some(true/false) = 成功/失败——失败卡才长驻，
    /// 成功卡随 end 收起，徽章位接棒呈现结果）
    pub ok: Option<bool>,
    /// 合并后的输出文本（stdout+stderr 投喂序；超出上限保尾巴）
    pub text: String,
    pub updated_at_ms: u64,
}

/// 动作输出事件（逐块广播；前端实时尾巴）
#[derive(Debug, Clone, serde::Serialize)]
pub struct CliActionLogEvent {
    pub key: String,
    /// 与 CliActionLog.kind 同源
    pub kind: String,
    /// 本批追加的文本（行界不保证）
    pub text: String,
    /// true = 动作进行中（begin 事件 text 为空、running=true）
    pub running: bool,
    /// 结局（仅 end 事件携带）
    pub ok: Option<bool>,
}

/// 留档文本上限（保尾巴）：包管理器输出极少超过几 KB，32KB 给超长 brew
/// 日志留足余量
const ACTION_LOG_CAP: usize = 32 * 1024;

pub struct CliState {
    tools: StdMutex<HashMap<String, CliTool>>,
    user: StdMutex<HashMap<String, CliUserEntry>>,
    tx: broadcast::Sender<CliEvent>,
    /// 动作输出广播（独立于清单事件通道——输出块不该触发前端全量重拉快照）
    log_tx: broadcast::Sender<CliActionLogEvent>,
    /// 各工具最近一次动作的输出留档（冷开详情页时拉取补齐）
    last_logs: StdMutex<HashMap<String, CliActionLog>>,
    seq: AtomicU64,
    scanning: AtomicBool,
    /// 被防重入挡下的扫描请求标记：当前扫描收尾后由持有者补跑一轮
    ///（2026-10-05 codex 事故：动作后重扫撞上在途扫描被 CAS 静默吞掉，
    /// 半更新窗口里丢失的条目从此再无自愈机会，见 run_cli_scan）
    scan_redrive: AtomicBool,
    /// Tools×Projects 依赖索引的项目侧视图（扫描轮重算；derived 数据不落盘）
    project_tools: StdMutex<Vec<ProjectLocalTools>>,
    /// 进行中的动作（二期更新/卸载；UI 局部 spinner 依据）
    pub(crate) active_actions: action::ActiveActions,
    /// 同源串行队列（0.9.1 ①）：npm 系/brew/cargo 各一条 permit=1 的队，
    /// 动作执行生命周期全程持槽（族划分语义见 action::ActionLane）
    pub(crate) action_lanes: action::ActionLanes,
    cache_path: Option<PathBuf>,
    user_path: Option<PathBuf>,
    persist_lock: StdMutex<()>,
}

/// 精确 (name, package) 是否已被 fresh 覆盖（有包名存根的收编判定）
fn fresh_ids_explicit(
    merged: &HashMap<String, CliTool>,
    name: &str,
    package: &Option<String>,
) -> bool {
    merged
        .values()
        .any(|t| t.name == name && t.package == *package)
}

/// NOTERM_SEED_DEMO 开启时演示条目跨扫描保留（关着时真扫描清掉假数据，
/// 不把演示工具烙进真实缓存）
fn keeps_demo_entries() -> bool {
    std::env::var("NOTERM_SEED_DEMO").is_ok()
}

impl CliState {
    pub fn new(cache_path: Option<PathBuf>, user_path: Option<PathBuf>) -> Self {
        let s = Self {
            tools: StdMutex::new(HashMap::new()),
            user: StdMutex::new(HashMap::new()),
            tx: broadcast::channel(64).0,
            log_tx: broadcast::channel(256).0,
            last_logs: StdMutex::new(HashMap::new()),
            seq: AtomicU64::new(0),
            scanning: AtomicBool::new(false),
            scan_redrive: AtomicBool::new(false),
            project_tools: StdMutex::new(Vec::new()),
            active_actions: action::ActiveActions::default(),
            action_lanes: action::ActionLanes::default(),
            cache_path,
            user_path,
            persist_lock: StdMutex::new(()),
        };
        s.load_from_disk();
        s
    }

    /// 载入两层持久化。坏档（读不了/解析不了/版本不认识）先隔离保现场
    /// 再降级为空：cache 可重建，user 是"永不重建"的人工标注——直接以
    /// 空表起步会在下次 persist 时把坏档覆盖掉，等于永久丢失。
    fn load_from_disk(&self) {
        if let Some(p) = &self.user_path {
            match Self::parse_store::<store::CliUserFile>(p) {
                Ok(Some(file)) => {
                    *self.user.lock().unwrap_or_else(|e| e.into_inner()) = file.entries;
                }
                Ok(None) => {}
                Err(()) => store::quarantine(p),
            }
        }
        if let Some(p) = &self.cache_path {
            match Self::parse_store::<store::CliCacheFile>(p) {
                Ok(Some(file)) => {
                    *self.tools.lock().unwrap_or_else(|e| e.into_inner()) =
                        file.tools.into_iter().map(|t| (t.key.clone(), t)).collect();
                }
                Ok(None) => {}
                Err(()) => store::quarantine(p),
            }
        }
        // 动作留档（cli-action-logs.json，与 cache 同目录派生）：冷开回看
        // 上次会话的动作终态（内存档在 begin 时清空，历史只剩这里）
        if let Some(p) = self.action_logs_path() {
            match Self::parse_store::<store::CliActionLogsFile>(&p) {
                Ok(Some(file)) => {
                    *self.last_logs.lock().unwrap_or_else(|e| e.into_inner()) = file.logs;
                }
                Ok(None) => {}
                Err(()) => store::quarantine(&p),
            }
        }
    }

    /// 解析一份存档：Ok(None) = 文件不存在（首次运行，无需隔离）；
    /// Err = 文件在但读不了/解析不了，或 version 不是认识的版本。版本
    /// 闸门先于结构反序列化——字段恰好兼容的未知版本静默混读只会得到
    /// 无告警的语义漂移；未来 v2 在此挂迁移函数，兼容读取或隔离降级。
    fn parse_store<T: serde::de::DeserializeOwned>(
        path: &std::path::Path,
    ) -> Result<Option<T>, ()> {
        let json = match std::fs::read_to_string(path) {
            Ok(j) => j,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        };
        let value: serde_json::Value = serde_json::from_str(&json).map_err(|_| ())?;
        if value.get("version").and_then(|v| v.as_u64()) != Some(store::FILE_VERSION as u64) {
            return Err(());
        }
        serde_json::from_value(value).map(Some).map_err(|_| ())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CliEvent> {
        self.tx.subscribe()
    }

    /// 动作输出的实时订阅（壳层转发为 cli-action-log 全局事件）
    pub fn subscribe_logs(&self) -> broadcast::Receiver<CliActionLogEvent> {
        self.log_tx.subscribe()
    }

    /// 某工具最近一次动作的输出留档（None = 该工具还没有过动作）
    pub fn action_log(&self, key: &str) -> Option<CliActionLog> {
        self.last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    /// 动作开始：清空旧留档并广播 begin（前端据此重置本地尾巴）
    pub(crate) fn begin_action_log(&self, key: &str, kind: &str) {
        let now = crate::types::now_ms();
        self.last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                key.to_string(),
                CliActionLog {
                    kind: kind.to_string(),
                    running: true,
                    ok: None,
                    text: String::new(),
                    updated_at_ms: now,
                },
            );
        let _ = self.log_tx.send(CliActionLogEvent {
            key: key.to_string(),
            kind: kind.to_string(),
            text: String::new(),
            running: true,
            ok: None,
        });
    }

    /// 追加一块输出（留档保尾巴 + 广播全量块——积压丢块的订阅端可从留档补齐）
    pub(crate) fn append_action_log(&self, key: &str, text: &str) {
        let mut logs = self.last_logs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(log) = logs.get_mut(key) else { return };
        log.text.push_str(text);
        let overflow = log.text.len().saturating_sub(ACTION_LOG_CAP);
        if overflow > 0 {
            log.text.drain(..overflow);
        }
        log.updated_at_ms = crate::types::now_ms();
        let event = CliActionLogEvent {
            key: key.to_string(),
            kind: log.kind.clone(),
            text: text.to_string(),
            running: true,
            ok: None,
        };
        drop(logs);
        let _ = self.log_tx.send(event);
    }

    /// 动作结束：落 running=false + 结局（失败卡长驻，成功卡前端收起）；
    /// 终态时机同步落盘（cli-action-logs.json）——重启后详情页/排查仍可回看
    pub(crate) fn end_action_log(&self, key: &str, ok: bool) {
        let mut logs = self.last_logs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(log) = logs.get_mut(key) else { return };
        log.running = false;
        log.ok = Some(ok);
        log.updated_at_ms = crate::types::now_ms();
        let event = CliActionLogEvent {
            key: key.to_string(),
            kind: log.kind.clone(),
            text: String::new(),
            running: false,
            ok: Some(ok),
        };
        drop(logs);
        self.persist_action_logs();
        let _ = self.log_tx.send(event);
    }

    /// 动作留档文件路径（cli-cache.json 同目录派生——留档跟随 cache 走，
    /// cache 缺席（纯内存态，如测试）不落盘）
    fn action_logs_path(&self) -> Option<std::path::PathBuf> {
        self.cache_path
            .as_ref()
            .map(|p| p.with_file_name("cli-action-logs.json"))
    }

    /// 留档终态落盘：整表写入（条目文本已按 ACTION_LOG_CAP 封顶，体量有界；
    /// 工具消失后的陈旧键随下一次任意动作的整表写入自然淘汰）
    fn persist_action_logs(&self) {
        let Some(path) = self.action_logs_path() else {
            return;
        };
        let logs = self
            .last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let file = store::CliActionLogsFile {
            version: store::FILE_VERSION,
            logs,
        };
        let _guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store::write_json_atomic(&path, &file);
    }

    /// 读取人工层配置的自定义命令（None = 未配置）
    pub fn user_command_for(&self, key: &str, check: bool) -> Option<String> {
        let user = self.user.lock().unwrap_or_else(|e| e.into_inner());
        let entry = user.get(key)?;
        if check {
            entry.check_cmd.clone()
        } else {
            entry.update_cmd.clone()
        }
    }

    /// 工具表只读快照（动作执行器查工具用）
    pub(crate) fn tools_snapshot(&self) -> HashMap<String, CliTool> {
        self.tools.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 广播一次清单变更（动作开始/结束时让 UI 重拉 spinner 状态）
    pub(crate) fn bump_event(&self) {
        self.bump();
    }

    fn bump(&self) -> u64 {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.tx.send(CliEvent { seq });
        seq
    }

    /// 合并快照：机器事实 + 人工层（人工归因为终局覆盖）+ 状态 + 排序
    pub fn snapshot(&self) -> CliSnapshot {
        let tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        let user = self.user.lock().unwrap_or_else(|e| e.into_inner());

        let mut entries: Vec<CliEntry> = tools
            .values()
            .map(|t| {
                let mut merged = t.clone();
                let user = user.get(&t.key);
                if let Some(u) = user
                    && let Some(m) = &u.attribution
                {
                    merged.attribution = manual_to_attribution(m);
                }
                // Agent 识别的人工终局层：kind=agent → Manual；kind=tool →
                // 一票否决（None）；None = 保留扫描管线的自动结论
                let kind = user.and_then(|u| u.kind);
                if let Some(k) = kind {
                    merged.agent_confidence = match k {
                        CliKind::Agent => Some(AgentConfidence::Manual),
                        CliKind::Tool => None,
                    };
                }
                let status = status::compute(&merged, user);
                // 版本查询源单点解析（server 分组查新直接消费，不再自推）
                let manual = status::manual_repo(user);
                let version_source = status::version_source(&merged, manual);
                let checkable = version_source.is_some();
                let source_ident = version_source
                    .as_ref()
                    .and_then(|t| status::source_ident(&merged, t));
                let repo_url = user
                    .and_then(|u| u.repo_url.clone())
                    .or_else(|| merged.repository.clone());
                CliEntry {
                    tool: merged,
                    status,
                    checkable,
                    version_source,
                    source_ident,
                    repo_url,
                    note: user.and_then(|u| u.note.clone()),
                    pinned: user.is_some_and(|u| u.pinned),
                    check_cmd: user.and_then(|u| u.check_cmd.clone()),
                    update_cmd: user.and_then(|u| u.update_cmd.clone()),
                    kind,
                }
            })
            .collect();
        status::sort_entries(&mut entries);
        CliSnapshot {
            tools: entries,
            seq: self.seq.load(Ordering::SeqCst),
            scanning: self.scanning.load(Ordering::SeqCst),
            running_actions: self.active_actions.snapshot(),
            project_tools: self
                .project_tools
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }

    /// Tools×Projects 依赖索引的项目侧视图写入（run_cli_scan 每轮调用；
    /// derived 数据不落盘）。值变化才广播——同轮 apply_scan 通常也会 bump，
    /// 这里只在"清单没变但项目索引变了"（如新登记项目带依赖）时补一枪事件
    pub fn set_project_tools(&self, project_tools: Vec<ProjectLocalTools>) {
        let mut slot = self.project_tools.lock().unwrap_or_else(|e| e.into_inner());
        if *slot == project_tools {
            return;
        }
        *slot = project_tools;
        drop(slot);
        self.bump();
    }

    /// 人工层写入（仅 GUI 走到；无 HTTP/MCP 入口）；true = 找到了工具。
    /// 锁序铁律：全程 **tools → user**（与 snapshot 相反方向的锁序曾是
    /// AB-BA 死锁——GUI 写备注与 HTTP 清单并发会双双永久挂起）
    pub fn set_user(&self, key: &str, patch: CliUserPatch) -> bool {
        // 自动层推断的仓库要先取到：生效绑定 = 人工层 repo_url > 自动层
        // repository（与 snapshot 合并同一公式），下方"绑定是否变了"的比较
        // 要拿它给解绑（人工层清空回退自动层）兜底
        let auto_repo = {
            let tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            if !tools.contains_key(key) && patch != CliUserPatch::default() {
                return false;
            }
            tools.get(key).and_then(|t| t.repository.clone())
        };
        let mut user = self.user.lock().unwrap_or_else(|e| e.into_inner());
        let entry = user.entry(key.to_string()).or_default();
        // 补丁应用前留档：旧人工层绑定（生效绑定比较的输入）+ 本次是否动了
        // repo_url（下方循环会把字段 move 出 patch）
        let old_user_repo = entry.repo_url.clone();
        let repo_touched = patch.repo_url.is_some();
        if let Some(note) = patch.note {
            entry.note = if note.trim().is_empty() {
                None
            } else {
                Some(note)
            };
        }
        if let Some(attr) = patch.attribution {
            entry.attribution = Some(attr);
        }
        if patch.clear_attribution == Some(true) {
            entry.attribution = None;
        }
        if let Some(kind) = patch.kind {
            entry.kind = Some(kind);
        }
        if patch.clear_kind == Some(true) {
            entry.kind = None;
        }
        for (field, value) in [
            (&mut entry.check_cmd, patch.check_cmd),
            (&mut entry.update_cmd, patch.update_cmd),
            (&mut entry.repo_url, patch.repo_url),
        ] {
            if let Some(v) = value {
                *field = if v.trim().is_empty() { None } else { Some(v) };
            }
        }
        if let Some(ignored) = patch.ignored {
            entry.ignored = ignored;
        }
        if let Some(pinned) = patch.pinned {
            entry.pinned = pinned;
        }
        // 绑定诚实语义（P2-1，2026-09-29 评审）：生效版本源变了（改绑到
        // 新仓库，或解绑——人工层清除后回退自动层/无源），旧 latest 是对着
        // 别的仓库查的结论，一并作废：清 latest、清 checked_at（回「未检
        // 查」），下轮检查/保存后的验证检查重填。同值保存（表单原样落盘）
        // 不触发——不能把已查到的结论反复抹掉。解绑同样清：无源不可查时
        // 留着旧 latest 只会展示过期对比。
        let binding_changed = repo_touched
            && ({
                let effective =
                    |manual: &Option<String>| manual.clone().or_else(|| auto_repo.clone());
                effective(&entry.repo_url) != effective(&old_user_repo)
            });
        drop(user);
        if binding_changed {
            // 锁序铁律保持单向：user 已释放再取 tools（绝不同时持有反向序）
            let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(t) = tools.get_mut(key) {
                t.latest = None;
                t.checked_at_ms = None;
            }
            drop(tools);
        }
        self.persist_user();
        self.bump();
        true
    }

    /// server 查回注册表最新版后的"告知"入口：只更新 latest 与检查时间戳，
    /// 不触碰其他事实。`latest` 以身份键索引；查不到的键不写（保留旧值），
    /// 传 None 值 = 标记未检查。
    pub fn set_latest(&self, latest: HashMap<String, Option<String>>) {
        let now = crate::types::now_ms();
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        for (key, value) in latest {
            if let Some(t) = tools.get_mut(&key) {
                t.latest = value;
                t.checked_at_ms = Some(now);
            }
        }
        drop(tools);
        self.persist_cache();
        self.bump();
    }

    /// server 查回注册表**元数据**（版本 + 简介/License + 版本历史）后的
    /// "告知"入口：latest 语义同 [`Self::set_latest`]（None = 确认不存在，
    /// 仍刷 checked_at）；description/license 缺席（None）保旧值——失败/字段
    /// 缺失不清已知的简介，与 latest 三态里"查询失败保留旧值"同一精神；
    /// history 与 latest 同批**覆盖**（版本历史跟着本次查询的真相源走，不
    /// 跨检查周期拼接）。引擎自己不发网络请求。
    pub fn set_meta(&self, meta: HashMap<String, CliRegistryMeta>) {
        if meta.is_empty() {
            return;
        }
        let now = crate::types::now_ms();
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        for (key, m) in meta {
            if let Some(t) = tools.get_mut(&key) {
                t.latest = m.latest;
                t.checked_at_ms = Some(now);
                if m.description.is_some() {
                    t.description = m.description;
                }
                if m.license.is_some() {
                    t.license = m.license;
                }
                // 版本历史同批覆盖（跟 latest 同一真相源）
                t.version_history = m.history;
            }
        }
        drop(tools);
        self.persist_cache();
        self.bump();
    }

    /// 升级动作后的即时版本回填：只写 version（探测所得），其余事实不动。
    /// 值没变化不广播——重扫无变化时 apply_scan 也不 bump，多余事件只会
    /// 让 UI 空刷。探测失败由调用方自行决定，不走这里。
    pub fn set_version(&self, key: &str, version: String) {
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = tools.get_mut(key) else {
            return;
        };
        if t.version.as_deref() == Some(version.as_str()) {
            return;
        }
        t.version = Some(version);
        drop(tools);
        self.persist_cache();
        self.bump();
    }

    /// 删除动作成功后的清单移除（P1 循环 C）：立即摘除条目 + 清动作输出
    /// 留档 + 广播，随后调用方还会跑一次全量重扫收尾。**人工层条目保留**——
    /// 与卸载语义对齐（用户 note/自定义命令/归因在重装回来时还在；卸载消失
    /// 走 apply_scan 的孤儿认领路径，不在这里动 user）。锁序：tools →
    /// last_logs（与 apply_scan / purge_demo_entries 同向）。
    pub fn remove_tool(&self, key: &str) -> bool {
        let removed = {
            let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            tools.remove(key).is_some()
        };
        if removed {
            // 消失工具的动作输出留档一并清（内存驻留不该比工具活得久）
            self.last_logs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(key);
            self.persist_cache();
            self.bump();
        }
        removed
    }

    /// 帮助输出解析结果的缓存写入（详情页按需拉取后调用）。
    /// Some(vec) 落盘——包括空 vec（拉过但无可解析内容，不再重试）；
    /// 值相同不广播。
    /// Agent 安装上报（MCP → HTTP → 此处）：按 bin 名或包名认领工具，
    /// 认领不到时记一条待认领存根（下次扫描收编），归因按证据合并只升不降。
    pub fn report_install(
        &self,
        name: &str,
        package: Option<&str>,
        version: Option<&str>,
        agent: &str,
    ) -> Attribution {
        let now = crate::types::now_ms();
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());

        // 认领目标必须确定：package 精确命中优先于 name 撞名，同级多候选
        //（不同目录的同名二进制并存是常态）按 key 字典序取最小——HashMap
        // 迭代序随机，归因落点不能看运气（落错目标，重启后还可能换一个）
        let existing_key = tools
            .values()
            .filter(|t| t.name == name || package.is_some_and(|p| t.package.as_deref() == Some(p)))
            .min_by_key(|t| {
                let exact = package.is_some_and(|p| t.package.as_deref() == Some(p));
                (u8::from(!exact), t.key.clone())
            })
            .map(|t| t.key.clone());
        let key = existing_key.unwrap_or_else(|| scan::stub_key(name, package));
        let tool = tools.entry(key.clone()).or_insert_with(|| CliTool {
            key: key.clone(),
            name: name.to_string(),
            path: String::new(),
            source: CliSource::Unknown,
            package: package.map(str::to_string),
            bins: None,
            version: None,
            latest: None,
            checked_at_ms: None,
            repository: None,
            install_cmd: None,
            installed_at_ms: None,
            cask: false,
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
            attribution: Attribution::unknown(),
        });
        if version.is_some() && tool.version.is_none() {
            tool.version = version.map(str::to_string);
        }
        if tool.installed_at_ms.is_none() {
            tool.installed_at_ms = Some(now);
        }
        let merged = attribution::merge(
            tool.attribution.clone(),
            Evidence::AgentReport {
                agent: agent.to_string(),
                at_ms: now,
            },
        );
        tool.attribution = merged.clone();
        drop(tools);
        self.persist_cache();
        self.bump();
        merged
    }

    /// 一次完整扫描的结果并入：事实字段以新扫描为准；`latest` 与自动归因
    /// 保留旧值除非新证据更强（重扫不能把查过的最新版丢回"未检查"）。
    /// 上报存根（pending）按 name/package 收编进真身（存根上的人工层配置
    /// 随之迁到真身键，见 adopt_orphaned_user_entries）；本轮没扫到的
    /// pending 存根保留（安装可能仍在进行），其余消失的工具（已卸载）移除
    /// ——但有消失保护（见函数内注释）：扫描竞态下没扫到 ≠ 已卸载。
    /// 返回是否真的有变化（无变化不落盘不广播，避免后台扫描刷事件）。
    pub fn apply_scan(&self, fresh: HashMap<String, CliTool>) -> bool {
        self.apply_scan_with(fresh, keeps_demo_entries(), &[])
    }

    /// apply_scan 的缺失感知入口（0.9.1 ④，`run_cli_scan` 专用）：`missing`
    /// 是本轮的名录 Agent 缺失判定（agent_meta::detect_missing 的结论——
    /// 家目录配置证据在场的适配器 kind）。seed/上报等旁路入口走
    /// [`Self::apply_scan`]（缺失语义为空 = 它们不掌握配置证据事实）。
    pub fn apply_scan_missing(
        &self,
        fresh: HashMap<String, CliTool>,
        missing: &[agent_meta::AgentMetaKind],
    ) -> bool {
        self.apply_scan_with(fresh, keeps_demo_entries(), missing)
    }

    /// apply_scan 的可参数化核心（keep_demo 供测试两态验证；missing 见
    /// [`Self::apply_scan_missing`]）
    pub fn apply_scan_with(
        &self,
        fresh: HashMap<String, CliTool>,
        keep_demo: bool,
        missing: &[agent_meta::AgentMetaKind],
    ) -> bool {
        let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        // 本轮扫到的名录适配器 kind（缺失支路的"该 Agent 整体缺席"半边在
        // 合并层自持：fresh 里还有同 kind 的任何条目时，消失的单形态是它
        // 自己的真卸载，不得借缺失支路赖着）
        let fresh_kinds: std::collections::HashSet<agent_meta::AgentMetaKind> = fresh
            .values()
            .filter_map(|t| agent::meta_kind(&t.name, t.package.as_deref()))
            .collect();
        // 旧 pending 存根，按 (name, package) 索引
        let pending: HashMap<(String, Option<String>), CliTool> = tools
            .iter()
            .filter(|(k, _)| k.starts_with("pending:"))
            .map(|(_, t)| ((t.name.clone(), t.package.clone()), t.clone()))
            .collect();

        let mut merged: HashMap<String, CliTool> = HashMap::new();
        for (key, mut new_tool) in fresh {
            // 收编匹配的上报存根（归因带入真身）：先精确 (name, package)，
            // 再回退 name-only——Agent 上报常省略 package（或写裸包名），
            // 只按精确匹配会让存根永远挂着，与真身重复且归因困在幽灵上
            if new_tool.attribution.kind == AttributionKind::Unknown {
                let exact = pending.get(&(new_tool.name.clone(), new_tool.package.clone()));
                let stub = exact.or_else(|| {
                    pending
                        .iter()
                        .find(|((n, p), _)| *n == new_tool.name && p.is_none())
                        .map(|(_, t)| t)
                });
                if let Some(stub) = stub {
                    new_tool.attribution = stub.attribution.clone();
                    if new_tool.installed_at_ms.is_none() {
                        new_tool.installed_at_ms = stub.installed_at_ms;
                    }
                }
            }
            if let Some(old) = tools.get(&key) {
                if new_tool.latest.is_none() {
                    new_tool.latest = old.latest.clone();
                    // 检查时间戳与 latest 同生共死：保留旧版就必须保留"何时查的"
                    new_tool.checked_at_ms = old.checked_at_ms;
                }
                if new_tool.version.is_none() {
                    // 版本同理：本轮探测/元数据瞬时失败不该把已知版本打回
                    // "版本未知"（真机 tapd-cli 踩过——探测抖动一轮即丢）。
                    // 成功读取永远覆盖，保鲜语义不变
                    new_tool.version = old.version.clone();
                }
                // 注册表元数据（简介/License/版本历史）由 server 写入、扫描不
                // 产出：fresh 恒 None，保留旧值（与 latest 同理——重扫不能把
                // 查过的简介/历史抹掉）。used_by 不在此列：dep_index 在
                // apply_scan 之前挂在 fresh 上，fresh 值即本轮重算结果
                if new_tool.description.is_none() {
                    new_tool.description = old.description.clone();
                }
                if new_tool.license.is_none() {
                    new_tool.license = old.license.clone();
                }
                if new_tool.version_history.is_none() {
                    new_tool.version_history = old.version_history.clone();
                }
                // Agent 识别合并（2026-09-29 起识别 = 内置名录 + 人工标记，
                // 依赖嗅探已删）：fresh 名录命中（Some(Known)）直接覆盖；
                // fresh None 时旧值保旧，唯一例外是旧值 Sniffed——遗留嗅探
                // 结论降级为 None 自愈清出（扫描管线已不再产出 Sniffed，存量
                // 缓存条目靠首轮扫描自动清退，不需要迁移）；Known 旧值不动
                if new_tool.agent_confidence.is_none()
                    && old.agent_confidence != Some(AgentConfidence::Sniffed)
                {
                    new_tool.agent_confidence = old.agent_confidence;
                }
                if new_tool.file_size.is_none() {
                    new_tool.file_size = old.file_size;
                }
                if new_tool.code_signed.is_none() {
                    new_tool.code_signed = old.code_signed;
                }
                // Agent 元数据（login_state/mcp_servers）**不在此列**：探测在
                // 每轮扫描管线尾部无条件重跑并直接覆盖（见 agent_meta.rs——
                // 登录态会轮换、MCP 挂载随时增删，保旧 = 拿过期事实撒谎；
                // fresh None 一样覆盖，探测失败呈现"未知"比呈现旧值诚实）
                new_tool.attribution = attribution::merge_attribution(
                    old.attribution.clone(),
                    new_tool.attribution.clone(),
                );
            }
            merged.insert(key, new_tool);
        }
        // 未被收编的 pending 存根保留（安装可能仍未完成或不在扫描范围）；
        // 无包名的存根只要 fresh 里出现了同名工具即视为已收编（不留幽灵）
        let uncovered: Vec<CliTool> = pending
            .into_iter()
            .filter(|((name, package), _)| match package {
                Some(_) => !fresh_ids_explicit(&merged, name, package),
                None => !merged.values().any(|t| t.name == *name),
            })
            .map(|(_, stub)| stub)
            .collect();
        for stub in uncovered {
            merged.insert(stub.key.clone(), stub);
        }
        // NOTERM_SEED_DEMO 注入的演示工具（demo: 前缀键）跨扫描保留——仅当
        // 验收环境开启时；否则真扫描会清掉它们（不能把假数据烙进真缓存）
        if keep_demo {
            for (k, t) in tools.iter() {
                if k.starts_with("demo:") {
                    merged.insert(k.clone(), t.clone());
                }
            }
        }
        // 消失保护（2026-10-05 codex 事故）：本轮没扫到 ≠ 已卸载。npm 系
        // 包管理器更新/安装的 reify 阶段会先把旧 bin 软链改名挪走、数秒后
        // 才建新链，恰在间隙里运行或收尾的扫描读不到该工具——旧实现无条件
        // 删除，codex 在与另一工具动作后重扫的竞态中整条蒸发（用户视角：
        // 更新完版本，工具从清单消失）。三条防线，命中任一即保旧一轮：
        // ① 该键有动作在途——NoTerm 自己发起的更新/卸载窗口内，半更新态
        // 是预期中的，条目归动作收尾的重扫负责；② 二进制路径仍在盘上
        // （symlink_metadata 不跟随软链——链接自身在场即算，断链宁可多留
        // 一轮也不误删）——真卸载链路（npm/brew uninstall、废纸篓）必删
        // 路径，文件还在就轮不到扫描宣判死亡；③ 名录 Agent 缺失态（0.9.1
        // ④，见循环内注释）。保护只认非空路径；pending 存根（收编逻辑管
        // 生命周期）与 demo 条目（keep_demo 管）不适用。
        {
            let active = self.active_actions.snapshot();
            for (k, t) in tools.iter() {
                if merged.contains_key(k) || k.starts_with("pending:") || k.starts_with("demo:") {
                    continue;
                }
                let on_disk = !t.path.is_empty() && std::fs::symlink_metadata(&t.path).is_ok();
                if active.contains_key(k) || on_disk {
                    merged.insert(k.clone(), t.clone());
                    continue;
                }
                // ③ 缺失支路：家目录配置证据在场（verdict 由
                // agent_meta::detect_missing 按适配器 kind 判定传入）且本轮
                // 该 kind 整体缺席 → 上一轮条目原样保留并打 cli_missing=true。
                // 保留的是上一轮扫描的事实（key/name/source/version 原样，
                // 不是本轮产物），持续缺失幂等（同值不广播）；二进制重新
                // 出现时 fresh 条目正常覆盖、标记自然清除。配置也被清掉
                // （verdict 不含该 kind）= 用户彻底清理，走下面的照旧删除。
                if let Some(kind) = agent::meta_kind(&t.name, t.package.as_deref())
                    && missing.contains(&kind)
                    && !fresh_kinds.contains(&kind)
                {
                    let mut kept = t.clone();
                    kept.cli_missing = true;
                    merged.insert(k.clone(), kept);
                }
            }
        }
        if *tools == merged {
            return false;
        }
        // 身份键变更（如分类规则修正 pipx→standalone）会让旧键上的人工层
        // 配置孤儿化——键消失但同名真身还在时按名认领，字段级填充（已有
        // 配置不覆盖）。pending 存根同样参与：被真身收编消失时，用户在
        // 存根条目上写过的人工层（上报到下轮扫描之间的窗口里）也随名迁移，
        // 不能静默蒸发。锁序：tools 已释放再取 user，与 set_user 的
        // tools→user 同向，无 AB-BA。
        // 消失工具的动作输出留档一并清（内存驻留不该比工具活得久）
        self.last_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| merged.contains_key(k));
        let vanished: Vec<(String, CliTool)> = tools
            .iter()
            .filter(|(k, t)| {
                !k.starts_with("demo:") && !merged.contains_key(*k) && !t.name.is_empty()
            })
            .map(|(k, t)| (k.clone(), t.clone()))
            .collect();
        *tools = merged;
        drop(tools);
        if !vanished.is_empty() {
            self.adopt_orphaned_user_entries(vanished);
        }
        self.persist_cache();
        self.bump();
        true
    }

    /// 启动净化：清除全部 `demo:` 前缀的演示条目（NOTERM_SEED_DEMO 未设时
    /// setup 阶段、首扫前调用）。seed_cli_demo 注入的假条目在带 env 的会话里
    /// 设计为跨扫描保留，会烙进 cli-cache.json——env 不在的后续会话（含正式
    /// 包）不能让验收假数据混在真实清单里（首扫前 UI 已从缓存呈现清单，等
    /// 首扫落地才清会漏出假数据）。缓存层与内存态都清；人工层 cli-user.json
    /// 理论上不会有 demo 键，发现即一并清。返回是否清掉了条目（无 demo 条目
    /// 时幂等：不动档、不广播）。
    pub fn purge_demo_entries(&self) -> bool {
        let mut changed = false;
        {
            // 锁序铁律：tools → last_logs / user（与 apply_scan / set_user 同向）
            let mut tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            let before = tools.len();
            tools.retain(|k, _| !k.starts_with("demo:"));
            if tools.len() != before {
                changed = true;
                // 消失工具的动作输出留档一并清（内存驻留不比工具活得久）
                self.last_logs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|k, _| !k.starts_with("demo:"));
            }
        }
        {
            let mut user = self.user.lock().unwrap_or_else(|e| e.into_inner());
            let before = user.len();
            user.retain(|k, _| !k.starts_with("demo:"));
            if user.len() != before {
                changed = true;
            }
        }
        if changed {
            self.persist_cache();
            self.persist_user();
            self.bump();
        }
        changed
    }

    /// 消失工具的同名真身认领旧人工层配置：只填空缺字段（note/归因/仓库/
    /// 自定义命令），布尔标记只在旧值为真时带入。认领方覆盖身份键变更的
    /// 旧键与被收编的 pending 存根键两种来源；认领目标在多个同名真身间
    /// 按 key 字典序取最小（HashMap 迭代序随机，认领不能看运气）。认不到
    /// （同名真身也没有）就保留原样——卸载后重装回来时配置还在。
    /// Agent 元数据（login_state/mcp_servers）不参与认领：它们是扫描事实
    /// 层字段、每轮探测无条件重探，旧值无保留价值（与人工层"永不重建"的
    /// 语义相反）。
    fn adopt_orphaned_user_entries(&self, vanished: Vec<(String, CliTool)>) {
        let tools = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        let mut user = self.user.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        for (old_key, old_tool) in vanished {
            let Some(orphan) = user.get(&old_key).cloned() else {
                continue;
            };
            let Some(target) = tools
                .values()
                .filter(|t| t.name == old_tool.name && t.key != old_key)
                .map(|t| t.key.clone())
                .min()
            else {
                continue;
            };
            let entry = user.entry(target).or_default();
            if entry.note.is_none() {
                entry.note = orphan.note;
            }
            if entry.attribution.is_none() {
                entry.attribution = orphan.attribution;
            }
            if entry.repo_url.is_none() {
                entry.repo_url = orphan.repo_url;
            }
            if entry.check_cmd.is_none() {
                entry.check_cmd = orphan.check_cmd;
            }
            if entry.update_cmd.is_none() {
                entry.update_cmd = orphan.update_cmd;
            }
            if entry.kind.is_none() {
                entry.kind = orphan.kind;
            }
            entry.ignored |= orphan.ignored;
            entry.pinned |= orphan.pinned;
            user.remove(&old_key);
            changed = true;
        }
        drop(user);
        drop(tools);
        if changed {
            self.persist_user();
        }
    }

    /// 扫描进行中标记（UI 可显示扫描态）
    pub fn scanning(&self) -> bool {
        self.scanning.load(Ordering::SeqCst)
    }

    /// CAS 抢占扫描权：true = 抢到（开始），false = 已有扫描在进行
    pub fn start_scanning(&self) -> bool {
        self.scanning
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn set_scanning(&self, v: bool) {
        self.scanning.store(v, Ordering::SeqCst);
    }

    /// 已有扫描在途时的补跑登记（run_cli_scan 的 CAS 早退路径调用）
    pub fn request_scan_redrive(&self) {
        self.scan_redrive.store(true, Ordering::SeqCst);
    }

    /// 扫描收尾时取走补跑标记：true = 期间有被挡下的请求，需要再跑一轮
    pub fn take_scan_redrive(&self) -> bool {
        self.scan_redrive.swap(false, Ordering::SeqCst)
    }

    fn persist_cache(&self) {
        let Some(path) = &self.cache_path else { return };
        let tools: Vec<CliTool> = self
            .tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let file = store::CliCacheFile {
            version: store::FILE_VERSION,
            tools,
        };
        let _guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store::write_json_atomic(path, &file);
    }

    fn persist_user(&self) {
        let Some(path) = &self.user_path else { return };
        let file = store::CliUserFile {
            version: store::FILE_VERSION,
            entries: self.user.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        };
        let _guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store::write_json_atomic(path, &file);
    }
}

fn manual_to_attribution(m: &ManualAttribution) -> Attribution {
    match m {
        ManualAttribution::Mine => Attribution {
            kind: AttributionKind::Manual,
            agent: None,
            evidence: None,
            at_ms: None,
        },
        ManualAttribution::Ai { agent } => Attribution {
            kind: AttributionKind::ManualAi,
            agent: agent.clone(),
            evidence: None,
            at_ms: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(key: &str, name: &str) -> CliTool {
        CliTool {
            key: key.into(),
            name: name.into(),
            path: format!("/bin/{name}"),
            source: CliSource::Standalone,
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
            attribution: Attribution::unknown(),
        }
    }

    #[test]
    fn source_tag_is_stable() {
        assert_eq!(CliSource::Homebrew.tag(), "brew");
        assert_eq!(CliSource::Standalone.tag(), "bin");
        assert_eq!(CliSource::Pnpm.tag(), "pnpm");
        assert_eq!(CliSource::Bun.tag(), "bun");
        assert_eq!(CliSource::Npx.tag(), "npx");
    }

    /// 仓库解析的宽容度矩阵：详情页手输、安装脚本 URL、SSH 形都要能吃
    #[test]
    fn parse_repo_url_accepts_real_world_shapes() {
        let p = |s: &str| parse_repo_url(s).map(|(k, r)| (format!("{k:?}"), r));
        assert_eq!(
            p("https://github.com/owner/repo"),
            Some(("GitHub".into(), "owner/repo".into()))
        );
        assert_eq!(
            p("github.com/owner/repo"),
            Some(("GitHub".into(), "owner/repo".into()))
        );
        // .git 后缀与尾斜杠
        assert_eq!(
            p("https://github.com/owner/repo.git/"),
            Some(("GitHub".into(), "owner/repo".into()))
        );
        // 安装脚本深路径截断：cnb 的 /-/ 与 github 的 releases/raw
        assert_eq!(
            p("https://cnb.cool/tapd.cn/skills/tapd-cli/-/git/raw/main/install.sh"),
            Some(("Cnb".into(), "tapd.cn/skills/tapd-cli".into()))
        );
        assert_eq!(
            p("https://github.com/o/r/releases/download/v1/install.sh"),
            Some(("GitHub".into(), "o/r".into()))
        );
        assert_eq!(
            p("https://raw.githubusercontent.com/o/r/main/install.sh"),
            Some(("GitHub".into(), "o/r".into()))
        );
        // SSH 形（通用 host → 规范化完整 URL）
        assert_eq!(
            p("git@gitlab.com:o/r.git"),
            Some(("Git".into(), "https://gitlab.com/o/r".into()))
        );
        // 自建 host → 通用 git 兜底（repo 字段是完整 URL）
        assert_eq!(
            p("https://git.mycorp.dev/team/tool"),
            Some(("Git".into(), "https://git.mycorp.dev/team/tool".into()))
        );
        // 解析不出：空、无路径、无 host 点号
        assert_eq!(p(""), None);
        assert_eq!(p("https://github.com"), None);
        assert_eq!(p("localhost/repo"), None);
    }

    /// 版本来源解耦的端到端语义：独立工具配仓库地址 → checkable 亮起、
    /// 人工层覆盖自动层推断、清除后回退
    #[test]
    fn repo_url_enables_checkable_and_user_overrides_inferred() {
        let state = CliState::new(None, None);
        let mut t = tool("bin:tapd:tapd", "tapd");
        t.repository = Some("https://cnb.cool/tapd.cn/skills/tapd-cli".into());
        state.apply_scan(HashMap::from([("bin:tapd:tapd".into(), t)]));
        let snap = state.snapshot();
        // 自动层推断即生效
        assert!(snap.tools[0].checkable);
        assert!(snap.tools[0].repo_url.is_some());

        // 人工层覆盖
        state.set_user(
            "bin:tapd:tapd",
            CliUserPatch {
                repo_url: Some("github.com/other/tapd".into()),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].repo_url.as_deref(),
            Some("github.com/other/tapd")
        );
        let vs = status::version_source(&snap.tools[0].tool, snap.tools[0].repo_url.as_deref());
        assert_eq!(
            vs,
            Some(VersionSource::GitRepo {
                host: GitHostKind::GitHub,
                repo: "other/tapd".into()
            })
        );

        // 空串清除 → 回退自动层
        state.set_user(
            "bin:tapd:tapd",
            CliUserPatch {
                repo_url: Some(String::new()),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert!(
            snap.tools[0]
                .repo_url
                .as_deref()
                .is_some_and(|u| u.contains("cnb.cool"))
        );
    }

    /// 绑定诚实语义（P2-1）：改绑/解绑使生效版本源变化 → 旧 latest 与
    /// checked_at 一并作废（状态回「未检查」，结论重查重填）；同值保存
    /// 不触发——表单原样落盘不能抹掉已查到的结论
    #[test]
    fn repo_rebinding_invalidates_stale_latest() {
        let state = CliState::new(None, None);
        let key = "bin:tman:tman";
        state.apply_scan(HashMap::from([(key.into(), tool(key, "tman"))]));
        let checked = |state: &CliState| {
            let e = &state.snapshot().tools[0];
            (e.tool.latest.clone(), e.tool.checked_at_ms, e.status)
        };

        // 旧绑定（github.com/a/b）下已查到、已盖时间戳
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some("github.com/a/b".into()),
                ..Default::default()
            },
        );
        state.set_latest(HashMap::from([(key.to_string(), Some("0.4.0".into()))]));
        let (latest, at, status) = checked(&state);
        assert_eq!(latest.as_deref(), Some("0.4.0"));
        assert!(at.is_some(), "查到即盖检查时间戳");
        assert_eq!(status, Some(CliStatus::UpToDate));

        // 改绑（新值非空且 ≠ 旧值）：latest/checked_at 清空、状态回未检查
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some("github.com/other/tman".into()),
                ..Default::default()
            },
        );
        assert_eq!(
            checked(&state),
            (None, None, Some(CliStatus::NotChecked)),
            "改绑后旧结论必须作废"
        );

        // 同值保存：不触发——已查到的结论不被原样落盘的表单反复抹掉
        state.set_latest(HashMap::from([(key.to_string(), Some("0.5.0".into()))]));
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some("github.com/other/tman".into()),
                ..Default::default()
            },
        );
        let (latest, at, status) = checked(&state);
        assert_eq!(latest.as_deref(), Some("0.5.0"));
        assert!(at.is_some(), "同值保存不动检查时间戳");
        assert_eq!(status, Some(CliStatus::UpToDate));

        // 解绑（空串清除，无自动层可退 → 生效绑定归 None）：同样清——
        // 无源不可查时留着旧 latest 只会展示过期对比
        state.set_user(
            key,
            CliUserPatch {
                repo_url: Some(String::new()),
                ..Default::default()
            },
        );
        assert_eq!(
            checked(&state),
            (None, None, None),
            "解绑后无更新源，不出状态（更不能留旧对比）"
        );
    }

    /// 人工标记 AI 不留 Agent 名也要成立：kind=manual_ai 独立于 manual，
    /// 展示层不再靠 agent 名是否存在来判"是不是 AI 装的"（真机反馈：
    /// 留空名字选择回落成"我装的"，像被强制填名）
    #[test]
    fn manual_ai_without_agent_name_keeps_ai_kind() {
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        state.set_user(
            "bin:x:x",
            CliUserPatch {
                attribution: Some(ManualAttribution::Ai { agent: None }),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::ManualAi
        );
        assert_eq!(snap.tools[0].tool.attribution.agent, None);

        // 留了名字：kind 相同，名字随行
        state.set_user(
            "bin:x:x",
            CliUserPatch {
                attribution: Some(ManualAttribution::Ai {
                    agent: Some("Claude Code".into()),
                }),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::ManualAi
        );
        assert_eq!(
            snap.tools[0].tool.attribution.agent.as_deref(),
            Some("Claude Code")
        );

        // 与 manual 同置信层级：同级不互相覆盖（rank 相等走保留）
        let manual = Attribution {
            kind: AttributionKind::Manual,
            agent: None,
            evidence: None,
            at_ms: None,
        };
        let manual_ai = Attribution {
            kind: AttributionKind::ManualAi,
            ..manual.clone()
        };
        assert_eq!(manual.rank(), manual_ai.rank());
    }

    #[test]
    fn user_layer_overrides_attribution_and_flags() {
        let dir = std::env::temp_dir().join(format!("nt-cli-test-{}", std::process::id()));
        let state = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));

        let ok = state.set_user(
            "bin:x:x",
            CliUserPatch {
                note: Some("内部工具".into()),
                attribution: Some(ManualAttribution::Mine),
                clear_attribution: None,
                ignored: Some(true),
                pinned: None,
                check_cmd: None,
                update_cmd: None,
                repo_url: None,
                kind: None,
                clear_kind: None,
            },
        );
        assert!(ok);

        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        let e = &snap.tools[0];
        assert_eq!(e.tool.attribution.kind, AttributionKind::Manual);
        assert_eq!(e.note.as_deref(), Some("内部工具"));
        assert_eq!(e.status, Some(CliStatus::Ignored));

        // 重建实例（模拟清缓存重扫）：人工层从 user.json 恢复，不丢
        let state2 = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        let snap2 = state2.snapshot();
        assert_eq!(
            snap2.tools[0].tool.attribution.kind,
            AttributionKind::Manual
        );
        assert!(snap2.tools[0].note.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_latest_only_touches_latest() {
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("npm:a:a".into(), {
            let mut t = tool("npm:a:a", "a");
            t.source = CliSource::Npm;
            t.package = Some("a".into());
            t
        })]));
        state.set_latest(HashMap::from([("npm:a:a".into(), Some("2.0.0".into()))]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.0.0"));
        assert_eq!(snap.tools[0].tool.version.as_deref(), Some("1.0.0"));
        assert_eq!(snap.tools[0].status, Some(CliStatus::UpdateAvailable));
    }

    /// 即时版本回填：值变了写入并广播、没变不广播、未知键安全无操作
    #[test]
    fn set_version_writes_and_bumps_only_on_change() {
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        let seq0 = state.snapshot().seq;
        state.set_version("bin:x:x", "2.0.0".into());
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.version.as_deref(), Some("2.0.0"));
        assert!(snap.seq > seq0, "值变化要广播");
        let seq1 = snap.seq;
        // 同值重写：不广播（重扫无变化时 apply_scan 也不 bump，别空刷 UI）
        state.set_version("bin:x:x", "2.0.0".into());
        assert_eq!(state.snapshot().seq, seq1);
        // 未知键：无操作不 panic
        state.set_version("nope", "9.9.9".into());
        assert_eq!(state.snapshot().seq, seq1);
    }

    /// 消失保护回归（2026-10-05 codex 事故）：本轮没扫到 ≠ 已卸载。
    /// 形态一：npm reify 间隙里旧链已挪走、新链未建——扫描结束时新链已
    /// 重建（扫描远慢于 npm），二进制路径回到盘上 → 条目必须保旧一轮；
    /// 路径真消失（uninstall 删链）才允许清掉
    #[test]
    fn apply_scan_keeps_unscanned_entry_while_binary_on_disk() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.path = "/bin/ls".into(); // 真实在盘的路径（darwin 测试机恒存在）
        state.apply_scan(HashMap::from([(
            "npm:@openai/codex:codex".into(),
            t.clone(),
        )]));
        // 空扫描（没扫到）+ 路径仍在 → 保旧；保旧 = 无变化（不广播不落盘，
        // 判定看快照而非返回值——旧实现在这里会删条目并返回 true）
        state.apply_scan(HashMap::new());
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1, "盘上还有二进制的条目不能被扫描清除");
        assert_eq!(snap.tools[0].tool.key, "npm:@openai/codex:codex");
        // 换成不存在的路径（模拟真卸载删链）再空扫 → 允许清掉
        let mut gone = t.clone();
        gone.path = "/nonexistent/noterm-disappear-guard".into();
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), gone)]));
        assert!(state.apply_scan(HashMap::new()));
        assert_eq!(state.snapshot().tools.len(), 0, "路径真消失后照常清理");
    }

    /// 消失保护回归形态二：扫描收尾落在动作执行窗口内（路径仍处于 reify
    /// 间隙、盘上不可见）——该键有动作在途就保旧，条目归动作收尾的重扫
    /// 负责；动作结束且路径仍不在 → 下一轮照常清理
    #[test]
    fn apply_scan_keeps_unscanned_entry_while_action_in_flight() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.path = "/nonexistent/noterm-codex-reify-gap".into();
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), t)]));
        // 动作在途（NoTerm 发起的更新正跑，bin 软链正被 npm 挪走）+ 空扫描
        assert!(
            state
                .active_actions
                .insert_if_absent("npm:@openai/codex:codex", action::CliAction::Update)
        );
        state.apply_scan(HashMap::new());
        assert_eq!(
            state.snapshot().tools.len(),
            1,
            "动作在途的条目不能被并发扫描清除"
        );
        // 动作结束、路径仍不存在（真卸载形态）→ 允许清掉
        state.active_actions.remove("npm:@openai/codex:codex");
        assert!(state.apply_scan(HashMap::new()));
        assert_eq!(state.snapshot().tools.len(), 0);
    }

    /// 空路径条目不受消失保护（保护只认非空路径——空路径无从复核，
    /// 维持"没扫到即移除"的旧语义；pending 存根另有收编逻辑管生命周期）
    #[test]
    fn apply_scan_disappear_guard_requires_path() {
        let state = CliState::new(None, None);
        let mut t = tool("bin:legacy:legacy", "legacy");
        t.path = String::new();
        state.apply_scan(HashMap::from([("bin:legacy:legacy".into(), t)]));
        assert!(state.apply_scan(HashMap::new()));
        assert_eq!(state.snapshot().tools.len(), 0);
    }

    /// 名录 Agent 缺失态（0.9.1 ④，消失保护的第三条独立支路）：家目录配置
    /// 证据在场但本轮没扫到 → 上一轮缓存条目原样保留并打 cli_missing=true
    /// （key/name/source/version/latest 都是上一轮扫描的事实，不因缺失改写）；
    /// 再一轮同样判定幂等（无变化不广播）。
    #[test]
    fn apply_scan_marks_roster_agent_missing_when_verdict_present() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.package = Some("@openai/codex".into());
        t.version = Some("1.2.0".into());
        t.latest = Some("1.3.0".into());
        // 路径不在盘上（消失保护②不命中）、无动作在途（①不命中）——
        // 只有缺失支路能保它
        t.path = "/nonexistent/noterm-missing-codex".into();
        let key = t.key.clone();
        state.apply_scan(HashMap::from([(key.clone(), t)]));

        use agent_meta::AgentMetaKind as K;
        assert!(state.apply_scan_missing(HashMap::new(), &[K::Codex]));
        let e = &state.snapshot().tools[0];
        assert_eq!(e.tool.key, key, "条目保留在清单里");
        assert!(e.tool.cli_missing, "打上缺失标记");
        assert_eq!(e.tool.name, "codex");
        assert_eq!(e.tool.version.as_deref(), Some("1.2.0"), "旧事实原样");
        assert_eq!(
            e.tool.latest.as_deref(),
            Some("1.3.0"),
            "查过的最新版随条目保留"
        );

        // 幂等：持续缺失的下一轮无变化（不落盘不广播）
        assert!(!state.apply_scan_missing(HashMap::new(), &[K::Codex]));
        assert!(state.snapshot().tools[0].tool.cli_missing);
    }

    /// 缺失判定的边界由合并层自持：即便 verdict 给了缺失，本轮 fresh 里
    /// 还有该 kind 的任何条目（另一安装形态活着）→ 消失的那条照旧删除
    ///（那是单形态真卸载，不是 Agent 缺失）
    #[test]
    fn apply_scan_missing_branch_requires_kind_absent_from_fresh() {
        let state = CliState::new(None, None);
        let mut npm_form = tool("npm:@openai/codex:codex", "codex");
        npm_form.package = Some("@openai/codex".into());
        npm_form.path = "/nonexistent/noterm-codex-npm".into();
        let mut bin_form = tool("bin:codex:/usr/local/bin", "codex");
        bin_form.path = "/nonexistent/noterm-codex-bin".into();
        state.apply_scan(HashMap::from([
            (npm_form.key.clone(), npm_form),
            (bin_form.key.clone(), bin_form.clone()),
        ]));
        // 本轮只扫到 bin 形态 + verdict 误给 Codex → npm 形态仍按真卸载删除
        let fresh: HashMap<String, CliTool> = HashMap::from([(bin_form.key.clone(), bin_form)]);
        use agent_meta::AgentMetaKind as K;
        assert!(state.apply_scan_missing(fresh, &[K::Codex]));
        let snap = state.snapshot();
        let keys: Vec<&str> = snap.tools.iter().map(|e| e.tool.key.as_str()).collect();
        assert_eq!(keys, vec!["bin:codex:/usr/local/bin"]);
        assert!(!snap.tools[0].tool.cli_missing);
    }

    /// 真卸载语义不变：verdict 为空（配置不在 = 用户彻底清掉）→ 消失照旧
    /// 删除，缺失支路不揽
    #[test]
    fn apply_scan_still_deletes_gone_agent_without_missing_verdict() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.package = Some("@openai/codex".into());
        t.path = "/nonexistent/noterm-codex-real-uninstall".into();
        state.apply_scan(HashMap::from([(t.key.clone(), t)]));
        assert!(state.apply_scan_missing(HashMap::new(), &[]));
        assert_eq!(
            state.snapshot().tools.len(),
            0,
            "配置不在 = 真卸载，照旧清理"
        );
    }

    /// 二进制回来：fresh 条目正常覆盖，缺失标记自然清除（fresh 事实字段
    /// 胜出，既有保旧语义不受缺失支路影响）
    #[test]
    fn apply_scan_clears_missing_flag_when_binary_returns() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.package = Some("@openai/codex".into());
        t.path = "/nonexistent/noterm-codex-return".into();
        t.latest = Some("1.3.0".into());
        let key = t.key.clone();
        state.apply_scan(HashMap::from([(key.clone(), t)]));
        use agent_meta::AgentMetaKind as K;
        state.apply_scan_missing(HashMap::new(), &[K::Codex]);
        assert!(state.snapshot().tools[0].tool.cli_missing);

        // 重装后新一轮扫到：cli_missing=false 覆盖，版本取本轮事实
        let mut back = tool("npm:@openai/codex:codex", "codex");
        back.package = Some("@openai/codex".into());
        back.version = Some("1.3.0".into());
        state.apply_scan_missing(HashMap::from([(key, back)]), &[]);
        let e = &state.snapshot().tools[0];
        assert!(!e.tool.cli_missing, "二进制回来即恢复常态");
        assert_eq!(e.tool.version.as_deref(), Some("1.3.0"));
    }

    /// cli_missing 序列化契约：serde default 旧档兼容（缺字段 = false），
    /// false 不落键（快照/缓存噪音控制），true 序列化进快照供前端消费
    #[test]
    fn cli_missing_field_is_additive_and_backward_compatible() {
        let t = tool("npm:x:x", "x");
        let json = serde_json::to_string(&t).unwrap();
        assert!(!json.contains("cli_missing"), "false 不序列化");
        let back: CliTool = serde_json::from_str(&json).unwrap();
        assert!(!back.cli_missing, "旧档缺字段反序列化为 false");

        let mut flagged = t.clone();
        flagged.cli_missing = true;
        let json2 = serde_json::to_string(&flagged).unwrap();
        assert!(json2.contains("cli_missing"));
        let back2: CliTool = serde_json::from_str(&json2).unwrap();
        assert!(back2.cli_missing);
    }

    /// 扫描补跑标记契约：request 置位、take 取走一次即复位（run_cli_scan
    /// 的 CAS 早退路径与收尾路径各调用一头，多次 request 合并为一次补跑）
    #[test]
    fn scan_redrive_flag_request_take_contract() {
        let state = CliState::new(None, None);
        assert!(!state.take_scan_redrive(), "无请求时不补跑");
        state.request_scan_redrive();
        state.request_scan_redrive();
        assert!(state.take_scan_redrive(), "有请求时补跑（多次合并为一次）");
        assert!(!state.take_scan_redrive(), "取走即复位");
    }

    /// 动作留档落盘（2026-10-05）：end 时写终态，重启（新 CliState 同路径）
    /// 可回看；纯内存态（无 cache 路径）不落盘也不 panic
    #[test]
    fn action_logs_persist_across_restart() {
        let dir = std::env::temp_dir().join(format!("nt-cli-alogs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let state = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
            state.begin_action_log("bin:x:x", "update");
            state.append_action_log("bin:x:x", "downloading 50%\n");
            state.append_action_log("bin:x:x", "Error: 403 rate limited\n");
            state.end_action_log("bin:x:x", false);
            assert!(
                dir.join("cli-action-logs.json").exists(),
                "终态时机必须落盘"
            );
        }
        // "重启"：同路径新实例，冷开回看上次会话的动作终态
        let state2 = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        let log = state2.action_log("bin:x:x").expect("重启后留档可回看");
        assert!(!log.running);
        assert_eq!(log.ok, Some(false));
        assert!(log.text.contains("403"));
        assert_eq!(log.kind, "update");
        // 纯内存态（测试无路径）：不落盘、end 不 panic
        let bare = CliState::new(None, None);
        bare.begin_action_log("k", "update");
        bare.end_action_log("k", true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn report_install_creates_stub_and_upgrades() {
        let state = CliState::new(None, None);
        let a1 = state.report_install("newcli", Some("newcli"), Some("0.1.0"), "Claude Code");
        assert_eq!(a1.kind, AttributionKind::Agent);
        assert_eq!(a1.agent.as_deref(), Some("Claude Code"));

        // 二次上报不降级已有归因；扫描收编存根后上报依然保持 Agent
        let mut t = tool(&scan::stub_key("newcli", Some("newcli")), "newcli");
        t.attribution = a1.clone();
        state.apply_scan(HashMap::from([(
            scan::stub_key("newcli", Some("newcli")),
            t,
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.attribution.kind, AttributionKind::Agent);
        assert_eq!(snap.tools[0].tool.version.as_deref(), Some("0.1.0"));
    }

    /// IPC round-trip：清除语义必须能经 JSON 表达（serde double-option 陷阱
    /// 的回归锁——`{"note": null}` 是"不改动"，空串才是清除）
    #[test]
    fn user_patch_json_round_trip_expresses_clear() {
        let p: CliUserPatch = serde_json::from_str(r#"{"note": null}"#).expect("合法载荷");
        assert_eq!(p.note, None, "null = 不改动（不是清除）");
        let p: CliUserPatch = serde_json::from_str(r#"{"note": ""}"#).unwrap();
        assert_eq!(p.note.as_deref(), Some(""), "空串 = 清除");
        let p: CliUserPatch =
            serde_json::from_str(r#"{"attribution": null, "clear_attribution": true}"#).unwrap();
        assert!(p.attribution.is_none(), "归因 null = 不改动");
        assert_eq!(p.clear_attribution, Some(true), "清除走显式布尔");

        // 引擎侧应用：空串清备注、clear_attribution 清归因
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        state.set_user(
            "bin:x:x",
            CliUserPatch {
                note: Some("内部工具".into()),
                attribution: Some(ManualAttribution::Mine),
                ..Default::default()
            },
        );
        assert!(state.set_user(
            "bin:x:x",
            CliUserPatch {
                note: Some("".into()),
                clear_attribution: Some(true),
                ..Default::default()
            },
        ));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].note, None, "空串清空备注");
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::Unknown
        );
    }

    /// AB-BA 死锁回归锁（P0 修复）：GUI 写人工层与 HTTP 清单读并发，
    /// 3 秒 watchdog 内双方必须都能完成
    #[test]
    fn snapshot_and_set_user_concurrent_without_deadlock() {
        let state = std::sync::Arc::new(CliState::new(None, None));
        state.apply_scan(HashMap::from([("bin:x:x".into(), tool("bin:x:x", "x"))]));
        let a = std::sync::Arc::clone(&state);
        let writer = std::thread::spawn(move || {
            for i in 0..200 {
                let patch = CliUserPatch {
                    note: Some(format!("n{i}")),
                    ..Default::default()
                };
                assert!(a.set_user("bin:x:x", patch));
            }
        });
        let b = std::sync::Arc::clone(&state);
        let reader = std::thread::spawn(move || {
            for _ in 0..200 {
                let _ = b.snapshot();
            }
        });
        let (w, r) = (
            std::thread::spawn(move || writer.join()),
            std::thread::spawn(move || reader.join()),
        );
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(w.join().unwrap().is_ok(), "写线程 300ms 内未完成（死锁）");
        assert!(r.join().unwrap().is_ok(), "读线程 300ms 内未完成（死锁）");
    }

    /// Agent 上报省略 package → 扫描到同名真身后按 name 收编，不留幽灵
    #[test]
    fn packageless_report_stub_adopted_by_name() {
        let state = CliState::new(None, None);
        state.report_install("claude", None, Some("2.0.0"), "Claude Code");
        // 真身：name 相同但带包名（扫描常态）
        let mut real = tool("npm:@scope/c:claude", "claude");
        real.source = CliSource::Npm;
        real.package = Some("@scope/c".into());
        state.apply_scan(HashMap::from([("npm:@scope/c:claude".into(), real)]));
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1, "幽灵存根被收编，不与真身并存");
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::Agent,
            "归因带入真身"
        );
    }

    /// pending 存根上的人工层配置随收编迁移：Agent 上报到下轮扫描之间
    /// 的窗口里，用户在存根条目上写的 note/自定义命令不能静默蒸发
    #[test]
    fn pending_stub_user_config_migrates_on_adoption() {
        let state = CliState::new(None, None);
        state.report_install("hello", Some("hello"), Some("1.0"), "agent");
        let stub_key = scan::stub_key("hello", Some("hello"));
        state.set_user(
            &stub_key,
            CliUserPatch {
                note: Some("装了玩玩".into()),
                check_cmd: Some("hello --check".into()),
                ..Default::default()
            },
        );
        // 真身扫描落地：存根消失，配置应随名迁移
        let mut real = tool("brew:hello", "hello");
        real.source = CliSource::Homebrew;
        real.package = Some("hello".into());
        state.apply_scan(HashMap::from([("brew:hello".into(), real)]));
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        assert_eq!(
            snap.tools[0].note.as_deref(),
            Some("装了玩玩"),
            "note 随收编迁移"
        );
        assert_eq!(snap.tools[0].check_cmd.as_deref(), Some("hello --check"));
    }

    /// report_install 认领确定性：package 精确命中优先，同名多候选按
    /// key 字典序取最小（HashMap 迭代序随机，归因落点不能看运气）
    #[test]
    fn report_install_claims_deterministically() {
        let state = CliState::new(None, None);
        let mut a = tool("bin:dup:/b", "dup");
        a.package = Some("zeta".into());
        let b = tool("bin:dup:/a", "dup");
        state.apply_scan(HashMap::from([
            ("bin:dup:/b".into(), a),
            ("bin:dup:/a".into(), b),
        ]));

        // package 命中者赢，即使它的 key 字典序更大
        state.report_install("dup", Some("zeta"), None, "agent");
        let claimed = state
            .snapshot()
            .tools
            .iter()
            .find(|t| t.tool.attribution.kind == AttributionKind::Agent)
            .map(|t| t.tool.key.clone())
            .unwrap();
        assert_eq!(claimed, "bin:dup:/b", "package 精确命中优先于 key 排序");

        // 无 package：同名双候选 → key 字典序最小者
        let state2 = CliState::new(None, None);
        let c = tool("bin:x:dup", "dup");
        let d = tool("bin:y:dup", "dup");
        state2.apply_scan(HashMap::from([
            ("bin:x:dup".into(), c),
            ("bin:y:dup".into(), d),
        ]));
        state2.report_install("dup", None, None, "agent");
        let claimed = state2
            .snapshot()
            .tools
            .iter()
            .find(|t| t.tool.attribution.kind == AttributionKind::Agent)
            .map(|t| t.tool.key.clone())
            .unwrap();
        assert_eq!(claimed, "bin:x:dup", "同级候选取 key 字典序最小");
    }

    /// 坏档/未知版本隔离：解析失败或 version 不认识 → 改名 .corrupt 保
    /// 现场、内存降级为空；首次运行（文件不存在）与合法 v1 档不被动
    #[test]
    fn bad_store_files_are_quarantined_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("nt-cli-quarantine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let user = dir.join("cli-user.json");
        let cache = dir.join("cli-cache.json");

        std::fs::write(&user, "{ not json").unwrap();
        std::fs::write(&cache, r#"{"version": 99, "tools": []}"#).unwrap();
        let state = CliState::new(Some(cache.clone()), Some(user.clone()));
        assert!(state.snapshot().tools.is_empty(), "坏档降级为空");
        assert!(
            user.with_extension("json.corrupt").exists(),
            "坏 user 档被隔离"
        );
        assert!(
            cache.with_extension("json.corrupt").exists(),
            "未知版本被隔离"
        );
        assert!(!user.exists() && !cache.exists(), "原位文件已让位");

        // 合法 v1 档照常载入、原样保留
        std::fs::write(&user, r#"{"version": 1, "entries": {}}"#).unwrap();
        let _ = CliState::new(Some(cache.clone()), Some(user.clone()));
        assert!(user.exists(), "合法档不被动");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_scan_demo_entries_follow_seed_flag() {
        // 演示保留是验收环境专属：默认（无 NOTERM_SEED_DEMO）真扫描清掉假数据，
        // 不能把演示工具烙进真实缓存
        let state = CliState::new(None, None);
        state.apply_scan_with(
            HashMap::from([("demo:brew:gh:gh".into(), tool("demo:brew:gh:gh", "gh"))]),
            false,
            &[],
        );
        state.apply_scan_with(HashMap::new(), false, &[]);
        assert_eq!(state.snapshot().tools.len(), 0, "默认语义：演示条目被清");

        // 验收语义（keep_demo=true）：跨扫描保留
        state.apply_scan_with(
            HashMap::from([("demo:brew:gh:gh".into(), tool("demo:brew:gh:gh", "gh"))]),
            true,
            &[],
        );
        state.apply_scan_with(HashMap::new(), true, &[]);
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        assert_eq!(snap.tools[0].tool.name, "gh");
    }

    /// 启动净化（2026-09-28 真机反馈）：带 env 的验收会话把 demo: 假条目烙进
    /// cli-cache.json 后，无 env 的后续会话必须在首扫前清掉——真实数据保留、
    /// 人工层 demo 键（理论不会有，防御性清理）一并清；无 demo 条目时幂等
    #[test]
    fn purge_demo_entries_clears_seed_data_and_keeps_real() {
        let dir = std::env::temp_dir().join(format!("nt-cli-purge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        // 真实条目 + 验收会话烙进档的 demo 条目（= 带 env 会话首轮扫描后的
        // 缓存终态：真扫描结果 + keep_demo 保留的演示条目并存）
        let mut real = tool("brew:gh", "gh");
        real.source = CliSource::Homebrew;
        real.package = Some("gh".into());
        state.apply_scan_with(
            HashMap::from([
                ("brew:gh".into(), real),
                ("demo:brew:gh:gh".into(), tool("demo:brew:gh:gh", "gh")),
            ]),
            true,
            &[],
        );
        // demo 键上的人工层配置（防御性清理的清理对象）+ 真实键的正常配置
        assert!(state.set_user(
            "demo:brew:gh:gh",
            CliUserPatch {
                note: Some("假数据".into()),
                ..Default::default()
            },
        ));
        assert!(state.set_user(
            "brew:gh",
            CliUserPatch {
                note: Some("真工具".into()),
                ..Default::default()
            },
        ));
        assert_eq!(state.snapshot().tools.len(), 2);

        // 无 env 会话的启动净化
        assert!(state.purge_demo_entries());
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1, "demo 清掉，真实条目保留");
        assert_eq!(snap.tools[0].tool.key, "brew:gh");
        // 人工层 demo 键一并清，真实键不受影响
        let user: store::CliUserFile =
            serde_json::from_str(&std::fs::read_to_string(dir.join("user.json")).unwrap()).unwrap();
        assert!(!user.entries.contains_key("demo:brew:gh:gh"));
        assert!(user.entries.contains_key("brew:gh"));
        // 净化落档：重建实例后假数据不再复活
        let state2 = CliState::new(Some(dir.join("cache.json")), Some(dir.join("user.json")));
        let keys: Vec<String> = state2
            .snapshot()
            .tools
            .iter()
            .map(|e| e.tool.key.clone())
            .collect();
        assert_eq!(keys, vec!["brew:gh".to_string()]);

        // 幂等：无 demo 条目时不动档不广播
        let seq = state2.snapshot().seq;
        assert!(!state2.purge_demo_entries());
        assert_eq!(state2.snapshot().seq, seq);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_scan_preserves_latest_and_upgrades_attribution() {
        let state = CliState::new(None, None);
        let mut old = tool("brew:gh", "gh");
        old.source = CliSource::Homebrew;
        old.latest = Some("2.101.0".into());
        state.apply_scan(HashMap::from([("brew:gh".into(), old)]));

        let mut fresh = tool("brew:gh", "gh");
        fresh.source = CliSource::Homebrew;
        fresh.attribution = Attribution {
            kind: AttributionKind::Inferred,
            agent: None,
            evidence: Some("brew install gh".into()),
            at_ms: None,
        };
        state.apply_scan(HashMap::from([("brew:gh".into(), fresh)]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.101.0"));
        assert_eq!(
            snap.tools[0].tool.attribution.kind,
            AttributionKind::Inferred
        );

        // 卸载消失
        state.apply_scan(HashMap::new());
        assert!(state.snapshot().tools.is_empty());
    }

    /// 瞬时探测失败不清已知版本；成功读取照常覆盖（保鲜不变）
    #[test]
    fn apply_scan_preserves_version_on_transient_probe_failure() {
        let state = CliState::new(None, None);
        let mut old = tool("bin:t:t", "t");
        old.version = Some("1.14.0".into());
        state.apply_scan(HashMap::from([("bin:t:t".into(), old)]));

        // 新一轮扫描探测失败（version=None）→ 保留旧版本
        let mut fresh = tool("bin:t:t", "t");
        fresh.version = None;
        state.apply_scan(HashMap::from([("bin:t:t".into(), fresh)]));
        assert_eq!(
            state.snapshot().tools[0].tool.version.as_deref(),
            Some("1.14.0"),
            "探测抖动不该打回版本未知"
        );

        // 探测恢复（拿到新值）→ 覆盖
        let mut fresh2 = tool("bin:t:t", "t");
        fresh2.version = Some("1.15.0".into());
        state.apply_scan(HashMap::from([("bin:t:t".into(), fresh2)]));
        assert_eq!(
            state.snapshot().tools[0].tool.version.as_deref(),
            Some("1.15.0")
        );
    }

    /// 身份键变更（pipx→standalone 分类修正）后，旧键的人工层配置由同名
    /// 真身认领：填空缺字段、不覆盖已有、卸载干净时原样保留
    #[test]
    fn orphaned_user_config_adopted_by_same_name_tool() {
        let state = CliState::new(None, None);
        let mut old = tool("pipx:tapd-cli:tapd-cli", "tapd-cli");
        old.source = CliSource::Pipx;
        old.package = Some("tapd-cli".into());
        state.apply_scan(HashMap::from([("pipx:tapd-cli:tapd-cli".into(), old)]));
        state.set_user(
            "pipx:tapd-cli:tapd-cli",
            CliUserPatch {
                check_cmd: Some("tapd-cli self check".into()),
                update_cmd: Some("tapd-cli self update".into()),
                ..Default::default()
            },
        );

        // 分类修正后同名工具换了身份键，旧键消失 → 配置认领到新键
        let mut fresh = tool("bin:tapd-cli:/x/.local/bin", "tapd-cli");
        fresh.path = "/x/.local/bin/tapd-cli".into();
        state.apply_scan(HashMap::from([(
            "bin:tapd-cli:/x/.local/bin".into(),
            fresh,
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools.len(), 1);
        assert_eq!(
            snap.tools[0].check_cmd.as_deref(),
            Some("tapd-cli self check"),
            "旧键配置跟到新键"
        );
        assert_eq!(
            snap.tools[0].update_cmd.as_deref(),
            Some("tapd-cli self update")
        );

        // 已有字段不被旧配置覆盖（用户后来设置的优先）
        state.set_user(
            "bin:tapd-cli:/x/.local/bin",
            CliUserPatch {
                update_cmd: Some("tapd-cli self update --yes".into()),
                ..Default::default()
            },
        );
        // 再来一次键变更（模拟又一次重分类）：update_cmd 不回退成旧值
        let mut fresh2 = tool("bin2:tapd-cli:/y", "tapd-cli");
        fresh2.path = "/y/tapd-cli".into();
        state.apply_scan(HashMap::from([("bin2:tapd-cli:/y".into(), fresh2)]));
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].update_cmd.as_deref(),
            Some("tapd-cli self update --yes")
        );

        // 全部消失（真卸载）→ 用户层条目原样保留（此时配置已随第二次键
        // 变更落在 bin2: 键上）；同键重装回来配置可用
        state.apply_scan(HashMap::new());
        assert!(state.snapshot().tools.is_empty());
        let mut reborn = tool("bin2:tapd-cli:/y", "tapd-cli");
        reborn.path = "/y/tapd-cli".into();
        state.apply_scan(HashMap::from([("bin2:tapd-cli:/y".into(), reborn)]));
        assert!(state.snapshot().tools[0].check_cmd.is_some());
    }

    /// Agent 识别的人工终局层矩阵：kind=agent → Manual；kind=tool → 一票
    /// 否决（None）；clear → 回退自动结论；扫描（apply_scan）不改写人工值
    #[test]
    fn manual_kind_is_final_over_auto_detection() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:@openai/codex:codex", "codex");
        t.source = CliSource::Npm;
        t.package = Some("@openai/codex".into());
        t.agent_confidence = Some(AgentConfidence::Known);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), t)]));
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "自动识别直接可见"
        );
        assert_eq!(snap.tools[0].kind, None);

        // 人工标记为 Agent → Manual（终局）
        state.set_user(
            "npm:@openai/codex:codex",
            CliUserPatch {
                kind: Some(CliKind::Agent),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence,
            Some(AgentConfidence::Manual)
        );
        assert_eq!(snap.tools[0].kind, Some(CliKind::Agent));

        // 人工标记为普通工具 → 一票否决（即便是名录成员）
        state.set_user(
            "npm:@openai/codex:codex",
            CliUserPatch {
                kind: Some(CliKind::Tool),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.agent_confidence, None);
        assert_eq!(snap.tools[0].kind, Some(CliKind::Tool));

        // 人工值不被扫描覆盖：重扫（自动层仍是 Known）不改写 Tool 否决
        let mut fresh = tool("npm:@openai/codex:codex", "codex");
        fresh.source = CliSource::Npm;
        fresh.package = Some("@openai/codex".into());
        fresh.agent_confidence = Some(AgentConfidence::Known);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), fresh)]));
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence, None,
            "人工 Tool 否决是终局，扫描不能翻案"
        );

        // 清除 → 回退自动结论
        state.set_user(
            "npm:@openai/codex:codex",
            CliUserPatch {
                clear_kind: Some(true),
                ..Default::default()
            },
        );
        let snap = state.snapshot();
        assert_eq!(
            snap.tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "清除人工标记后自动结论接棒"
        );
        assert_eq!(snap.tools[0].kind, None);
    }

    /// IPC round-trip：kind 的设定/清除在 JSON 载荷上可表达（serde
    /// double-option 陷阱——null 是"不改动"，清除必须走显式布尔）
    #[test]
    fn user_patch_kind_json_round_trip() {
        let p: CliUserPatch = serde_json::from_str(r#"{"kind": "agent"}"#).unwrap();
        assert_eq!(p.kind, Some(CliKind::Agent));
        let p: CliUserPatch = serde_json::from_str(r#"{"kind": null}"#).unwrap();
        assert_eq!(p.kind, None, "null = 不改动（不是清除）");
        let p: CliUserPatch = serde_json::from_str(r#"{"clear_kind": true}"#).unwrap();
        assert_eq!(p.clear_kind, Some(true));
        // 未知值拒收（不静默吞成 None——那是"不改动"，语义完全不同）
        assert!(serde_json::from_str::<CliUserPatch>(r#"{"kind": "robot"}"#).is_err());
    }

    /// set_meta：latest 三态 + description/license 缺席保旧值 + checked_at
    /// 同生共死；未知键安全无操作
    #[test]
    fn set_meta_latest_three_state_and_meta_keeps_old() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:a:a", "a");
        t.source = CliSource::Npm;
        t.package = Some("a".into());
        t.description = Some("旧简介".into());
        t.license = Some("MIT".into());
        state.apply_scan(HashMap::from([("npm:a:a".into(), t)]));

        // 查到新版 + 新简介：全写
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta {
                latest: Some("2.0.0".into()),
                description: Some("新简介".into()),
                license: Some("Apache-2.0".into()),
                ..Default::default()
            },
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.0.0"));
        assert_eq!(snap.tools[0].tool.description.as_deref(), Some("新简介"));
        assert_eq!(snap.tools[0].tool.license.as_deref(), Some("Apache-2.0"));
        assert!(snap.tools[0].tool.checked_at_ms.is_some());
        assert_eq!(snap.tools[0].status, Some(CliStatus::UpdateAvailable));

        // 查到但字段缺失（description/license None）：版本照写、简介保旧
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta {
                latest: Some("2.1.0".into()),
                description: None,
                license: None,
                ..Default::default()
            },
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("2.1.0"));
        assert_eq!(
            snap.tools[0].tool.description.as_deref(),
            Some("新简介"),
            "字段缺失不清已知的简介"
        );
        assert_eq!(snap.tools[0].tool.license.as_deref(), Some("Apache-2.0"));

        // 确认不存在（404）：latest 归 None（诚实覆盖）、简介仍保旧
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta::default(),
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest, None);
        assert!(snap.tools[0].tool.description.is_some());
    }

    /// Agent 识别合并矩阵（2026-09-29 裁定：识别 = 内置名录 + 人工标记）：
    /// fresh 名录命中（Known）覆盖旧值；fresh None 时旧 Known 保旧；旧值
    /// Sniffed（遗留嗅探结论）遇 fresh None 降级为 None 自愈清出
    #[test]
    fn apply_scan_agent_confidence_merge_matrix() {
        let mk = |confidence: Option<AgentConfidence>| {
            let mut t = tool("npm:askdev:askdev", "askdev");
            t.source = CliSource::Npm;
            t.package = Some("askdev".into());
            t.agent_confidence = confidence;
            t
        };

        // fresh Known 覆盖旧 Sniffed：包后来进了内置名录，名录证据说了算
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([(
            "npm:askdev:askdev".into(),
            mk(Some(AgentConfidence::Sniffed)),
        )]));
        state.apply_scan(HashMap::from([(
            "npm:askdev:askdev".into(),
            mk(Some(AgentConfidence::Known)),
        )]));
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "fresh 名录命中覆盖旧值"
        );

        // fresh None + 旧 Known：保旧（识别=名录，旧结论不是嗅探产物，不打回）
        state.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Known),
            "Known 旧值不受 fresh None 影响"
        );

        // fresh None + 旧 Sniffed：降级 None——扫描管线已不产出 Sniffed，
        // 存量缓存条目靠这条自愈降级在首轮扫描清出去
        let state2 = CliState::new(None, None);
        state2.apply_scan(HashMap::from([(
            "npm:askdev:askdev".into(),
            mk(Some(AgentConfidence::Sniffed)),
        )]));
        assert_eq!(
            state2.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Sniffed),
            "遗留条目在重扫前仍按缓存呈现"
        );
        state2.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        assert_eq!(
            state2.snapshot().tools[0].tool.agent_confidence,
            None,
            "遗留 Sniffed 随首轮扫描降级，不赖在 Agent 清单里"
        );

        // fresh None + 旧 None：保持 None
        let state3 = CliState::new(None, None);
        state3.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        state3.apply_scan(HashMap::from([("npm:askdev:askdev".into(), mk(None))]));
        assert_eq!(state3.snapshot().tools[0].tool.agent_confidence, None);
    }

    /// Agent 元数据合并语义（P1 循环 A）：**每轮直接覆盖**——登录态会轮换、
    /// MCP 挂载随时增删，保旧 = 拿过期事实撒谎（与 code_signed 的保旧语义
    /// 刻意相反；探测器见 agent_meta.rs）。fresh None 同样覆盖：探测失败
    /// 呈现"未知"（不渲染）比呈现旧值诚实
    #[test]
    fn apply_scan_agent_meta_overwrites_each_round() {
        let mut old = tool("npm:@openai/codex:codex", "codex");
        old.package = Some("@openai/codex".into());
        old.agent_confidence = Some(AgentConfidence::Known);
        old.login_state = Some(true);
        old.mcp_servers = Some(vec!["noterm".into(), "exa".into()]);
        let state = CliState::new(None, None);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), old)]));

        // 新一轮探测：登录态翻转 + 挂载清空 → 直接覆盖
        let mut fresh = tool("npm:@openai/codex:codex", "codex");
        fresh.package = Some("@openai/codex".into());
        fresh.agent_confidence = Some(AgentConfidence::Known);
        fresh.login_state = Some(false);
        fresh.mcp_servers = Some(vec![]);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), fresh)]));
        let t = &state.snapshot().tools[0].tool;
        assert_eq!(t.login_state, Some(false), "登录态翻转直接覆盖");
        assert_eq!(t.mcp_servers, Some(vec![]), "诚实空态覆盖旧名单");

        // 探测失败（None，如配置文件被删）也覆盖：不留旧值冒充事实
        let mut fresh2 = tool("npm:@openai/codex:codex", "codex");
        fresh2.package = Some("@openai/codex".into());
        fresh2.agent_confidence = Some(AgentConfidence::Known);
        state.apply_scan(HashMap::from([("npm:@openai/codex:codex".into(), fresh2)]));
        let t = &state.snapshot().tools[0].tool;
        assert_eq!(t.login_state, None);
        assert_eq!(t.mcp_servers, None);
    }

    /// 旧缓存含遗留 "sniffed" 置信度的反序列化兼容 + 自愈链路（2026-09-29
    /// 裁定删嗅探层）：旧 cli-cache.json 的 Sniffed 条目必须能载入（删
    /// variant 会炸旧档），重扫前照常呈现，首轮扫描（fresh 无名录命中）
    /// 即降级清出——不需要迁移
    #[test]
    fn legacy_cache_with_sniffed_confidence_loads_and_self_heals() {
        let dir = std::env::temp_dir().join(format!("nt-cli-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("cache.json");
        std::fs::write(
            &cache,
            r#"{
                "version": 1,
                "tools": [{
                    "key": "npm:askdev:askdev", "name": "askdev", "path": "/opt/homebrew/bin/askdev",
                    "source": "npm", "package": "askdev", "version": "0.3.2",
                    "agent_confidence": "sniffed",
                    "attribution": {"kind": "unknown"}
                }]
            }"#,
        )
        .unwrap();
        let state = CliState::new(Some(cache), None);
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            Some(AgentConfidence::Sniffed),
            "旧档的遗留 Sniffed 反序列化不炸"
        );

        // 首轮重扫（工具仍在，但名录无命中）→ 遗留结论降级清出
        let mut fresh = tool("npm:askdev:askdev", "askdev");
        fresh.source = CliSource::Npm;
        fresh.package = Some("askdev".into());
        fresh.version = Some("0.3.2".into());
        state.apply_scan(HashMap::from([("npm:askdev:askdev".into(), fresh)]));
        assert_eq!(
            state.snapshot().tools[0].tool.agent_confidence,
            None,
            "存量误报随首轮扫描自愈"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// serde 旧缓存兼容：无新字段（agent_confidence/file_size/code_signed/
    /// login_state/mcp_servers/description/license/kind）的 cli-cache.json /
    /// cli-user.json 反序列化不炸，新字段全为 None（additive 增量的回归锁）
    #[test]
    fn old_store_json_without_new_fields_loads() {
        let cache: store::CliCacheFile = serde_json::from_str(
            r#"{
                "version": 1,
                "tools": [{
                    "key": "brew:gh:gh", "name": "gh", "path": "/opt/homebrew/bin/gh",
                    "source": "homebrew", "package": "gh", "version": "2.97.0",
                    "attribution": {"kind": "unknown"}
                }]
            }"#,
        )
        .unwrap();
        let t = &cache.tools[0];
        assert_eq!(t.agent_confidence, None);
        assert_eq!(t.file_size, None);
        assert_eq!(t.code_signed, None);
        assert_eq!(t.login_state, None);
        assert_eq!(t.mcp_servers, None);
        assert_eq!(t.description, None);
        assert_eq!(t.license, None);
        assert_eq!(t.version_history, None);
        assert_eq!(t.used_by, None);

        let user: store::CliUserFile = serde_json::from_str(
            r#"{"version": 1, "entries": {"brew:gh:gh": {"note": "x", "pinned": true}}}"#,
        )
        .unwrap();
        assert_eq!(user.entries["brew:gh:gh"].kind, None);
    }

    /// 版本历史（P1 循环 B）语义锁：随 set_meta **覆盖**（与 latest 同批——
    /// 查到即写、404 归 None），apply_scan 保旧（server 写入的查询产物，
    /// 扫描不产出、重扫不能抹掉）
    #[test]
    fn version_history_overwrites_on_check_and_survives_rescan() {
        let state = CliState::new(None, None);
        let mut t = tool("npm:a:a", "a");
        t.source = CliSource::Npm;
        t.package = Some("a".into());
        state.apply_scan(HashMap::from([("npm:a:a".into(), t)]));

        // 检查查到：history 随 latest 一并写入
        let hist = vec![
            VersionPoint {
                version: "2.0.0".into(),
                iso_time: "2026-09-20T00:00:00.000Z".into(),
            },
            VersionPoint {
                version: "1.0.0".into(),
                iso_time: "2026-01-01T00:00:00.000Z".into(),
            },
        ];
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta {
                latest: Some("2.0.0".into()),
                history: Some(hist.clone()),
                ..Default::default()
            },
        )]));
        assert_eq!(state.snapshot().tools[0].tool.version_history, Some(hist));

        // 重扫（fresh 无 history）：保旧——重扫不能把查过的历史抹掉
        let mut fresh = tool("npm:a:a", "a");
        fresh.source = CliSource::Npm;
        fresh.package = Some("a".into());
        state.apply_scan(HashMap::from([("npm:a:a".into(), fresh)]));
        assert!(
            state.snapshot().tools[0].tool.version_history.is_some(),
            "apply_scan 保旧"
        );

        // 404（确认不存在）：latest 与 history 一并归 None（同批同真相源）
        state.set_meta(HashMap::from([(
            "npm:a:a".to_string(),
            CliRegistryMeta::default(),
        )]));
        let snap = state.snapshot();
        assert_eq!(snap.tools[0].tool.latest, None);
        assert_eq!(snap.tools[0].tool.version_history, None);
    }

    /// serde 旧缓存兼容：version_history 条目仍带 summary 字段的
    /// cli-cache.json（2026-10-13 摘要功能移除前的存量档）反序列化不炸、
    /// 字段被忽略（未知字段默认跳过——删档不是升级的先决条件）
    #[test]
    fn old_history_with_summary_field_loads() {
        let cache: store::CliCacheFile = serde_json::from_str(
            r#"{
                "version": 1,
                "tools": [{
                    "key": "npm:a:a", "name": "a", "path": "/opt/homebrew/bin/a",
                    "source": "npm", "package": "a", "version": "1.0.0",
                    "version_history": [
                        {"version": "2.0.0", "iso_time": "2026-09-20T00:00:00.000Z", "summary": "旧档摘要"}
                    ],
                    "attribution": {"kind": "unknown"}
                }]
            }"#,
        )
        .unwrap();
        let hist = cache.tools[0].version_history.as_ref().unwrap();
        assert_eq!(hist[0].version, "2.0.0", "旧档条目照常载入");
    }

    /// Tools×Projects 依赖索引的引擎侧挂载语义：used_by 由 dep_index 挂在
    /// fresh 上随 apply_scan 入表（每轮重算覆盖，不保旧）；项目侧
    /// project_tools 随快照出、变化才广播
    #[test]
    fn dep_index_mounts_used_by_and_project_tools() {
        let state = CliState::new(None, None);
        let mut npm = tool("npm:esbuild:esbuild", "esbuild");
        npm.source = CliSource::Npm;
        npm.package = Some("esbuild".into());
        let mut cargo_t = tool("cargo:ripgrep:rg", "rg");
        cargo_t.source = CliSource::Cargo;
        cargo_t.package = Some("ripgrep".into());
        let mut fresh = HashMap::from([
            ("npm:esbuild:esbuild".into(), npm.clone()),
            ("cargo:ripgrep:rg".into(), cargo_t.clone()),
        ]);
        let projects = vec![
            (
                "p1".to_string(),
                "前端项目".to_string(),
                "/x/p1".to_string(),
            ),
            (
                "p2".to_string(),
                "Rust 项目".to_string(),
                "/x/p2".to_string(),
            ),
        ];
        // 模拟 run_cli_scan 的接线顺序：attach → set_project_tools → apply_scan
        let local = dep_index::attach(&mut fresh, &projects);
        state.set_project_tools(local);
        state.apply_scan(fresh);

        let snap = state.snapshot();
        let esbuild = snap
            .tools
            .iter()
            .find(|e| e.tool.name == "esbuild")
            .unwrap();
        assert_eq!(esbuild.tool.used_by, None, "没有项目使用时为 None");

        // 有项目索引命中：双向挂载（工具侧 used_by + 项目侧 project_tools）
        let mut fresh2 = HashMap::from([
            ("npm:esbuild:esbuild".into(), npm),
            ("cargo:ripgrep:rg".into(), cargo_t),
        ]);
        let index = HashMap::from([
            (
                "esbuild".to_string(),
                vec![("p1".to_string(), "前端项目".to_string())],
            ),
            (
                "ripgrep".to_string(),
                vec![("p2".to_string(), "Rust 项目".to_string())],
            ),
        ]);
        dep_index::mount_used_by(&mut fresh2, &index);
        let local = dep_index::project_tools(&fresh2, &projects, &index);
        let seq0 = snap.seq;
        state.set_project_tools(local.clone());
        let seq1 = state.snapshot().seq;
        assert!(seq1 > seq0, "project_tools 变化要广播");
        state.apply_scan(fresh2);

        let snap = state.snapshot();
        let esbuild = snap
            .tools
            .iter()
            .find(|e| e.tool.name == "esbuild")
            .unwrap();
        assert_eq!(
            esbuild.tool.used_by.as_deref(),
            Some(
                &[UsedByProject::Project {
                    id: "p1".into(),
                    name: "前端项目".into()
                }][..]
            ),
            "used_by 挂在工具上（id 是跳转键 + name 只管展示）"
        );
        let rg = snap.tools.iter().find(|e| e.tool.name == "rg").unwrap();
        assert_eq!(
            rg.tool.used_by.as_deref(),
            Some(
                &[UsedByProject::Project {
                    id: "p2".into(),
                    name: "Rust 项目".into()
                }][..]
            )
        );
        assert_eq!(snap.project_tools.len(), 2);
        let p1 = snap
            .project_tools
            .iter()
            .find(|p| p.project_id == "p1")
            .unwrap();
        assert_eq!(p1.project_name, "前端项目");
        assert_eq!(
            p1.tools,
            vec![("npm:esbuild:esbuild".to_string(), "esbuild".to_string())]
        );

        // 下一轮项目不再使用（索引清空）：整轮覆盖回 None，不保旧
        let mut fresh3 = HashMap::from([("npm:esbuild:esbuild".into(), {
            let mut t = tool("npm:esbuild:esbuild", "esbuild");
            t.source = CliSource::Npm;
            t.package = Some("esbuild".into());
            t
        })]);
        let local = dep_index::attach(&mut fresh3, &[]);
        state.set_project_tools(local);
        state.apply_scan(fresh3);
        let snap = state.snapshot();
        let esbuild = snap
            .tools
            .iter()
            .find(|e| e.tool.name == "esbuild")
            .unwrap();
        assert_eq!(esbuild.tool.used_by, None, "整轮覆盖，不保旧");
        assert!(snap.project_tools.is_empty());

        // 幂等：同值重复写不广播
        let seq = state.snapshot().seq;
        state.set_project_tools(Vec::new());
        assert_eq!(state.snapshot().seq, seq);
    }
}
