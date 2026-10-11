/** 与 noterm-engine 的 ServiceStatus 对齐（Rust 侧 serde snake_case） */
export type ServiceStatus = "starting" | "running" | "stopped" | "error"

/** 启动展示窗口：进入 running 后的前 3 秒仍呈现"启动中"——进程已起、服务未必就绪 */
export const STARTING_WINDOW_MS = 3000

/** 技术栈条目（引擎从项目目录自动探测；与 Rust StackInfo 对齐） */
export interface StackInfo {
  /** 语言/运行时名，如 Node.js / Rust / Python / Docker */
  name: string
  /** 清单明确锁定的版本（如 .nvmrc 内容），未锁定则缺省 */
  version?: string
}

/** 崩溃自动重启策略（与 Rust RestartPolicy 对齐，serde snake_case；默认 never） */
export type RestartPolicy = "always" | "on_failure" | "never"

/** 项目配置——与 Rust noterm_engine::ProjectConfig 字段一一对应 */
export interface ProjectConfig {
  id: string
  name: string
  /** 备注（可选）：人话用途说明，卡片与列表副行展示 */
  note?: string
  /** 工作目录 */
  path: string
  /** 启动命令（shell 模式） */
  command: string
  env: Record<string, string>
  /** 访问入口（给用户点击的 URL，可选） */
  url?: string
  /** true 表示 url 由引擎从日志自动识别；手动填写后为 false */
  url_auto?: boolean
  /** 无界面服务（No UI）：不学习/探测访问入口，不出「打开」（open_with 第三档） */
  no_ui?: boolean
  /** 崩溃自动重启策略（缺省视为 never） */
  restart?: RestartPolicy
  /** 分组标签（P1 项目分组；可被搜索过滤） */
  tags?: string[]
  /** 技术栈（引擎在 add/update 时从 path 自动探测，前端只读展示） */
  stacks?: StackInfo[]
}

/** 结构化失败归因码（引擎 FailReason 的 serde 形状）：单元变体 = snake 字符串，
 *  带数据变体 = { crash_loop: { attempts } }。文案前端渲染（i18n failReason.*） */
export type FailReason =
  | "port_in_use"
  | "missing_dependency"
  | "command_not_found"
  | "path_not_found"
  | "permission_denied"
  | "unexpected_exit"
  | "spawn_failed"
  | "repeated_exit"
  | { crash_loop: { attempts: number } }

/** 服务实时状态快照；seq 单调递增用于丢弃乱序事件 */
export interface ServiceState {
  status: ServiceStatus
  pid?: number
  exit_code?: number
  message?: string
  /** 结构化失败归因；message 此时是纯技术细节（exit code / OS 错误原文） */
  fail_reason?: FailReason
  /** 最近一次进入 running 的 Unix 毫秒时间戳（运行时长推算用） */
  started_at_ms?: number
  seq: number
}

/** 列表项：配置 + 当前状态 */
export interface ServiceSnapshot {
  config: ProjectConfig
  state: ServiceState
}

/** 状态变更事件（Rust 侧全局广播经 service-event 转发） */
export interface ServiceEvent {
  project_id: string
  state: ServiceState
}

/** 配置变更事件（当前仅访问入口自动识别时发出，经 service-config 转发） */
export interface ConfigEvent {
  project_id: string
  url?: string | null
}

export type LogStream = "out" | "err"

export interface LogLine {
  ts_ms: number
  /** 引擎级单调序号：同一行无论经实时事件还是 tail 回放到达都相同（启动回填去重用） */
  seq: number
  stream: LogStream
  text: string
}

/** 日志事件（service-log 转发） */
export interface LogEvent {
  project_id: string
  line: LogLine
}

// ---------- 详情页右栏「实时体检」（引擎环回填，3s 轮询增量） ----------

/** 一帧资源采样（进程树合计；CPU 为单核百分比之和，可 >100） */
export interface MetricsSample {
  ts_ms: number
  cpu_percent: number
  mem_bytes: number
}

/** 进程树的一行（depth 用于缩进画树，领头进程为 0） */
export interface ProcRow {
  pid: number
  name: string
  cpu_percent: number
  mem_bytes: number
  depth: number
}

/** 一次访问入口探测结果（连接失败与 4xx/5xx 都是 ok=false，但信号不同） */
export interface ProbeRecord {
  ts_ms: number
  ok: boolean
  status?: number
  latency_ms: number
  error?: string
}

/** 操作者归因（gui/api/mcp/system） */
export type AuditActor = "gui" | "api" | "mcp" | "system"

/** 一条动态事件（动作种别 + 操作者 + 细节） */
export interface AuditEvent {
  ts_ms: number
  project_id: string
  actor: AuditActor
  action: "start" | "stop" | "restart" | "crash" | "exit" | "learn_url" | "adopt"
  detail?: string
}

/** live_detail 的一次回填：打开即有完整历史，无需热身 */
export interface LiveDetail {
  metrics: MetricsSample[]
  /** 仅运行中非空 */
  processes: ProcRow[]
  probes: ProbeRecord[]
  events: AuditEvent[]
}

/** 清单识别结果（detect_project_command 命令返回；null 表示无把握推断，留空给用户手填） */
export interface DetectedCommand {
  command: string
  /** 识别来源清单/入口文件名（如 package.json），UI 标注"已根据 xx 识别，可修改" */
  source: string
  /** 同步探测到的目录技术栈 */
  stacks?: StackInfo[]
  /** 命中目录（相对查询目录，"." 即查询目录本身；detect_subprojects 时为子目录名） */
  dir: string
  /** 清单里的描述（description；缺省回退包名），用作备注预填 */
  note?: string
}

/** 容器目录的子项目候选（detect_subprojects 返回，用户选择其一导入） */
export interface SubprojectCandidate {
  /** 子项目完整路径（父目录 + 子目录名） */
  path: string
  /** 子目录名（默认作为项目名） */
  name: string
  command: string
  source: string
  /** 清单描述或包名（备注预填） */
  note: string
}

/** MCP 接入信息（设置页展示/复制）。bin_path 优先为 staged copy 的稳定
 *  路径（app 数据目录 bin/noterm-mcp，跨更新不变）；bin_ready=false 表示
 *  staging 尚未落位（如 dev 未构建 mcp），片段区应显示提示而非假路径 */
export interface McpInfo {
  port: number
  token: string
  bin_path: string
  bin_ready: boolean
}

/** 新建项目时的表单输入（id 由引擎生成） */
export type NewProjectInput = Partial<
  Pick<ProjectConfig, "id" | "note" | "url" | "url_auto" | "no_ui" | "restart" | "tags">
> &
  Pick<ProjectConfig, "name" | "path" | "command" | "env">
