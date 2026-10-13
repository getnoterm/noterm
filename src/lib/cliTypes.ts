/**
 * CLI 工具清单域类型：与 crates/noterm-engine/src/cli/mod.rs 的 serde 形状一一对应
 * （snake_case；新增来源 additive，前端遇到未知来源按 unknown 兜底）。
 */

export type CliSource =
  | "homebrew"
  | "npm"
  | "pnpm"
  | "bun"
  | "cargo"
  | "pipx"
  | "go"
  | "npx"
  | "standalone"
  | "unknown"

export type CliStatus = "update_available" | "up_to_date" | "not_checked" | "ignored"

export type AttributionKind = "manual" | "manual_ai" | "agent" | "inferred" | "unknown"

/** Agent 识别置信度（引擎扫描产出：manual = 人工标记终局、known = 内置
 *  名录。依赖嗅探已按 2026-09-29 裁定整层删除，引擎不再产出 sniffed） */
export type AgentConfidence = "manual" | "known"

/** 人工层条目类别（Agent 识别兜底；undefined = 自动识别） */
export type CliKind = "agent" | "tool"

/** 安装归因（人工修正在快照层已覆盖为 manual） */
export interface Attribution {
  kind: AttributionKind
  agent?: string
  evidence?: string
  at_ms?: number
}

/** 注册表的逐版发布记录（npm time / crates.io versions；brew 与 git 源不产出） */
export interface VersionPoint {
  version: string
  /** ISO 8601 发布时间（相对时间由前端计算） */
  iso_time: string
}

/** Tools×Projects 依赖索引的项目侧视图（cli 快照携带；每轮扫描重算） */
export interface ProjectLocalTools {
  project_id: string
  project_name: string
  /** 该项目依赖里命中全局清单的工具：(身份键, 显示名)，名称序 */
  tools: [string, string][]
}

/** Tools×Projects 依赖索引的工具侧条目：id 是跳转键（项目名会重名/会改，
 *  id 稳定），name 只管展示。旧档 untagged 兼容：id 缺省 = 旧缓存的名字
 *  字符串形态，跳转回落按名解析（下一轮扫描重挂为新形态） */
export interface UsedByProject {
  id?: string
  name: string
}

/** 扫描事实 + 人工层合并后的工具条目 */
export interface CliTool {
  key: string
  name: string
  path: string
  source: CliSource
  package?: string
  /** 同包其余命令名（多 bin 包聚合；主命令是 name，不在此列） */
  bins?: string[]
  version?: string
  latest?: string
  /** 上次最新版检查时间（节流依据；与 latest 同生共死） */
  checked_at_ms?: number
  /** 归因推断的来源仓库（curl|sh 安装证据；人工层 repo_url 优先） */
  repository?: string
  /** 归因捕获的安装命令原文（仓库类工具的复制式升级建议） */
  install_cmd?: string
  installed_at_ms?: number
  /** Homebrew cask（Caskroom 软链认定）：升级/卸载命令带 --cask */
  cask?: boolean
  /** Agent 识别结论（undefined = 不是 Agent / 人工否决）；引擎快照单点判定 */
  agent_confidence?: AgentConfidence
  /** 独立安装工具的文件大小（字节；undefined = 非独立安装/不可得） */
  file_size?: number
  /** 独立安装工具的代码签名（undefined = 不可判定，不渲染） */
  code_signed?: boolean
  /** Agent 登录态（引擎 agent_meta 家目录配置探测）：true/false = 已探得
   *  （已登录/未登录）；undefined = 未适配或配置文件缺失（凭据可能在
   *  Keychain——未知留尊严，不渲染） */
  login_state?: boolean
  /** Agent 挂载的 MCP server 名单（配置文件 mcpServers/mcp_servers 键名）：
   *  空数组 = 读了配置但没有挂载（诚实空态）；undefined = 未适配/无配置文件。
   *  名单含 "noterm" = 该 Agent 已接入 NoTerm（自举通道，前端出徽标） */
  mcp_servers?: string[]
  /** 注册表简介（server 查回后写入；undefined = 未查到） */
  description?: string
  /** 注册表许可证（同上） */
  license?: string
  /** 注册表版本历史（server 查回后随检查覆盖；brew/git 源不产出——
   *  undefined = 未查到或源不支持，不渲染时间线） */
  version_history?: VersionPoint[]
  /** 使用该工具（作为项目依赖）的已登记项目（Tools×Projects 依赖索引，
   *  每轮扫描重算；undefined = 没有项目使用，不渲染区块） */
  used_by?: UsedByProject[]
  /** CLI 未找到（引擎判定：家目录配置还在但命令行程序不在——npm reify
   *  间隙/卸载残态；serde default false）：行内出 warn 徽标、隐藏更新/卸载
   *  动作，详情照常可开（login/MCP 等配置事实继续可探）；重装后自动恢复 */
  cli_missing?: boolean
  /** --help 解析出的子命令列表（详情页按需拉取后缓存） */
  attribution: Attribution
}

/** 版本查询源（与引擎 serde 外部标签形态对齐：单元变体是字符串、
 *  GitRepo 是 {GitRepo:{host,repo}}；server 分组查新消费，前端不消费） */
export type VersionSource =
  | "NpmRegistry"
  | "CratesIo"
  | "BrewApi"
  | "BrewCaskApi"
  | { GitRepo: { host: string; repo: string } }

/** 快照条目：引擎算好状态与人工层字段，前端直接消费 */
export interface CliEntry {
  tool: CliTool
  /** None/undefined = 无更新源（未配仓库地址的独立安装等），任何状态都是谎话 */
  status: CliStatus | null
  /** 有更新源可查（注册表或 git 仓库；引擎单点判定，前端据此显隐检查类控件） */
  checkable?: boolean
  /** 生效的版本查询源（引擎单点解析：人工 repo > 安装通道注册表 > 名录 npm
   *  身份 > 自动 repo 兜底；server 分组查新消费，前端可忽略） */
  version_source?: VersionSource
  /** 该查询源的 ident（包名 / "owner/repo"；standalone Agent 为名录 npm 身份） */
  source_ident?: string
  /** 生效的版本来源仓库（人工层 repo_url > 自动层推断；None = 未认定） */
  repo_url?: string
  note?: string
  pinned: boolean
  /** 人工层自定义命令（独立工具的自检/自升级通道） */
  check_cmd?: string
  update_cmd?: string
  /** 人工层 Agent 标记（undefined = 自动识别；Some 时 agent_confidence 为终局值） */
  kind?: CliKind
}

export interface CliSnapshot {
  tools: CliEntry[]
  seq: number
  /** 扫描进行中（UI loading 态；空清单 + 扫描中 ≠ 空结果） */
  scanning: boolean
  /** 进行中的动作（key → update/uninstall/remove；局部 spinner 与禁用态依据） */
  running_actions?: Record<string, "update" | "uninstall" | "remove">
  /** Tools×Projects 依赖索引的项目侧视图（项目详情「本地工具」区块） */
  project_tools?: ProjectLocalTools[]
}

/** CLI 清单变更事件（载荷只有 seq，收到后全量重拉） */
export interface CliEvent {
  seq: number
}

/** 人工修正归因的值（serde externally tagged：unit 变体是裸字符串） */
export type ManualAttribution = "mine" | { ai: { agent?: string } }

/**
 * 人工层写补丁（IPC 语义与 serde 对齐）：字段缺省 = 不改动。
 * 「清除」必须用显式语义——`null` 在 IPC 上反序列化为"缺省"（serde
 * double-option 陷阱）：备注清除 = note 传空串；归因清除 = clear_attribution。
 */
export interface CliUserPatch {
  /** 空串 = 清除备注 */
  note?: string
  attribution?: ManualAttribution
  /** true = 清除人工归因（回退自动层） */
  clear_attribution?: boolean
  ignored?: boolean
  pinned?: boolean
  /** 自定义检查/升级命令；空串 = 清除 */
  check_cmd?: string
  update_cmd?: string
  /** 版本来源仓库（github.com/o/r 等，可缺 scheme）；空串 = 清除（回退自动层推断） */
  repo_url?: string
  /** 人工 Agent 标记（agent/tool）；清除走 clear_kind */
  kind?: CliKind
  /** true = 清除人工 Agent 标记（回退自动识别） */
  clear_kind?: boolean
}

/** 某工具最近一次动作的输出留档（引擎内存尾巴） */
export interface CliActionLog {
  kind: "check" | "update" | "uninstall" | string
  running: boolean
  /** 结局（null = 进行中；成功卡随 end 收起，失败卡长驻） */
  ok: boolean | null
  text: string
  updated_at_ms?: number
}

/** 动作输出事件（逐块广播；begin 为 running=true 且空文本） */
export interface CliActionLogEvent {
  key: string
  kind: string
  text: string
  running: boolean
  ok: boolean | null
}
