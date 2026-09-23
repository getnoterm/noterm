/**
 * CLI 工具清单域类型：与 crates/noterm-engine/src/cli/mod.rs 的 serde 形状一一对应
 * （snake_case；新增来源 additive，前端遇到未知来源按 unknown 兜底）。
 */

export type CliSource = "homebrew" | "npm" | "cargo" | "pipx" | "go" | "standalone" | "unknown"

export type CliStatus = "update_available" | "up_to_date" | "not_checked" | "ignored"

export type AttributionKind = "manual" | "agent" | "inferred" | "unknown"

/** 安装归因（人工修正在快照层已覆盖为 manual） */
export interface Attribution {
  kind: AttributionKind
  agent?: string
  evidence?: string
  at_ms?: number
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
  installed_at_ms?: number
  attribution: Attribution
}

/** 快照条目：引擎算好状态与人工层字段，前端直接消费 */
export interface CliEntry {
  tool: CliTool
  /** None/undefined = 无更新源（独立安装等），任何状态都是谎话——不显示徽章 */
  status: CliStatus | null
  /** 有更新源可查（引擎单点判定；前端据此显隐检查类控件） */
  checkable?: boolean
  note?: string
  pinned: boolean
  /** 人工层自定义命令（独立工具的自检/自升级通道） */
  check_cmd?: string
  update_cmd?: string
}

export interface CliSnapshot {
  tools: CliEntry[]
  seq: number
  /** 扫描进行中（UI loading 态；空清单 + 扫描中 ≠ 空结果） */
  scanning: boolean
  /** 进行中的动作（key → update/uninstall；局部 spinner 与禁用态依据） */
  running_actions?: Record<string, "update" | "uninstall">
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
}
