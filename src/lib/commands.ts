import { invoke } from "@tauri-apps/api/core"
import type { CliActionLog, CliSnapshot, CliUserPatch } from "./cliTypes"
import type {
  DetectedCommand,
  LiveDetail,
  LogLine,
  McpInfo,
  NewProjectInput,
  ServiceSnapshot,
  ServiceState,
} from "./types"

/** 检测到的一个终端（设置页下拉选项） */
export interface TerminalApp {
  /** open -a 用的应用名（bundle 文件名去 .app；也是持久化存档值） */
  id: string
  /** 展示名 */
  name: string
}

/** terminal_list 的返回：选项 + 当前默认 */
export interface TerminalList {
  current: string
  apps: TerminalApp[]
}

/** 三态代理模式（设置 → 网络）；Rust 侧 ProxyMode 的 serde 形态 */
export type ProxyMode = { mode: "auto" } | { mode: "direct" } | { mode: "custom"; url: string }

/** 网络 pane 完整配置（Rust 侧 NetworkConfig 扁平 serde 形态：模式字段
 *  与绕过/服务开关同层）；旧档缺省字段由 Rust 兜底 */
export type NetworkConfig = ProxyMode & {
  bypass: string[]
  pass_to_services: boolean
}

/** get_network_settings 的返回：配置 + 生效来源 + Auto 两来源透明化数据（地址已抹凭据） */
export interface NetworkSettings {
  config: NetworkConfig
  effective_source: "shell_env" | "system_proxy" | "custom" | "direct"
  effective_address: string | null
  auto_shell: string | null
  auto_system: string | null
}

/** test_proxy 的返回 */
export interface ProxyTestResult {
  ok: boolean
  elapsed_ms: number
  detail: string | null
}

/** restart_running_services 的返回：成功数 + 失败的 (名称, 错误) 对 */
export interface RestartRunningResult {
  ok_count: number
  failed: [string, string][]
}

/**
 * 类型化的 Tauri command 封装。
 * 命令名与 src-tauri/src/lib.rs 的 generate_handler 清单一一对应。
 */
export const api = {
  engineInfo: () => invoke<string>("engine_info"),

  /** "打开已有项目"：从目录清单文件推断启动命令（无把握时返回 null） */
  detectProjectCommand: (path: string) =>
    invoke<DetectedCommand | null>("detect_project_command", { path }),

  /** 容器目录：只扫一层列举可运行的子项目候选（用户选择导入哪个） */
  detectSubprojects: (path: string) => invoke<DetectedCommand[]>("detect_subprojects", { path }),

  /** 系统强调色（十六进制）；未设置/读取失败返回 null（保留应用默认蓝） */
  readAccentColor: () => invoke<string | null>("read_accent_color"),

  listProjects: () => invoke<ServiceSnapshot[]>("list_projects"),

  addProject: (config: NewProjectInput) => invoke<string>("add_project", { config }),

  updateProject: (config: NewProjectInput & { id: string }) =>
    invoke<void>("update_project", { config }),

  removeProject: (id: string) => invoke<void>("remove_project", { id }),

  startService: (id: string) => invoke<ServiceState>("start_service", { id }),

  stopService: (id: string) => invoke<ServiceState>("stop_service", { id }),

  restartService: (id: string) => invoke<ServiceState>("restart_service", { id }),

  tailLogs: (id: string, n = 300) => invoke<LogLine[]>("tail_logs", { id, n }),

  /** 清空项目日志：内存环 + 持久化文件一起清 */
  clearProjectLogs: (id: string) => invoke<void>("clear_project_logs", { id }),

  /** 详情页右栏实时体检回填：资源曲线 / 进程树 / 探活 / 动态（3s 轮询） */
  liveDetail: (id: string) => invoke<LiveDetail>("live_detail", { id }),

  /** 拖拽落点校验：路径是否为目录 */
  pathIsDir: (path: string) => invoke<boolean>("path_is_dir", { path }),

  /** 设置页：MCP 接入信息（端口 / 令牌 / noterm-mcp 二进制路径） */
  mcpInfo: () => invoke<McpInfo>("mcp_info"),

  /** 打开设置独立窗口（壳层单例语义：已开则置前；⌘, 与工具栏入口共用） */
  openSettings: () => invoke<void>("open_settings"),

  /** 语言切换同步（托盘菜单文案跟随；未知值 Rust 侧归一到 zh） */
  setLocale: (locale: string) => invoke<void>("set_locale", { locale }),

  /** 系统辅助功能「降低透明度」当前值（变化经 reduce-transparency 事件推送） */
  reduceTransparency: () => invoke<boolean>("reduce_transparency"),

  // ---------- 网络（设置 → 网络；0.9.2） ----------

  /** 完整网络配置 + 生效来源 + Auto 两来源透明化数据（地址已抹凭据） */
  networkSettings: () => invoke<NetworkSettings>("get_network_settings"),

  /** 保存网络配置（模式/绕过列表/服务开关；Rust 校验 + 持久化 + 即时生效） */
  networkSet: (config: NetworkConfig) => invoke<void>("set_network_settings", { config }),

  /** 测试连接：对候选模式做真实握手（探测 brew 版本数据源） */
  networkTestProxy: (mode: ProxyMode) => invoke<ProxyTestResult>("test_proxy", { mode }),

  /** 批量重启运行中的服务（网络设置变更后的「重启 N 个服务」） */
  networkRestartRunning: () => invoke<RestartRunningResult>("restart_running_services"),

  // ---------- 终端集成（目录语义；默认终端在设置页选择） ----------

  /** 检测到的终端清单 + 当前默认（设置页下拉数据源） */
  terminalList: () => invoke<TerminalList>("terminal_list"),

  /** 在默认终端中打开目录（项目工作目录 / 工具二进制目录） */
  terminalOpen: (dir: string) => invoke<void>("terminal_open", { dir }),

  /** 设置默认终端（壳层持久化，立即生效） */
  terminalSetDefault: (terminalId: string) => invoke<void>("terminal_set_default", { terminalId }),

  // ---------- CLI 工具清单域 ----------

  /** 清单快照（含人工层合并与状态计算） */
  cliSnapshot: () => invoke<CliSnapshot>("cli_snapshot"),

  /** 触发后台重扫；false = 已有扫描在进行 */
  cliRescan: () => invoke<boolean>("cli_rescan"),

  /** 查询工具最新版本（传 key 只查该工具；结果经 cli-event 推送回填） */
  cliCheckUpdates: (key?: string) => invoke<void>("cli_check_updates", { key }),

  /** 人工层写入（归因修正/备注/忽略/置顶；仅 GUI 有此入口） */
  cliSetUser: (key: string, patch: CliUserPatch) => invoke<void>("cli_set_user", { key, patch }),

  /** 执行工具动作（更新/卸载/独立工具删除；仅 GUI 入口，结果错误 reject 回 toast） */
  cliRunAction: (key: string, action: "update" | "uninstall" | "remove") =>
    invoke<void>("cli_run_action", { key, action }),

  /** 执行人工层自定义命令（check 返回解析/原始结果文本；仅 GUI 入口） */
  cliRunUserCommand: (key: string, kind: "check" | "update") =>
    invoke<string>("cli_run_user_command", { key, kind }),

  /** 拉取帮助全文（--help → -h → help 三通道实时执行；不缓存，仅 GUI 入口） */
  cliFetchHelp: (key: string) => invoke<string>("cli_fetch_help", { key }),

  /** 某工具最近一次动作的输出留档（详情页动作输出卡冷开补齐） */
  cliActionLog: (key: string) => invoke<CliActionLog | null>("cli_action_log", { key }),
}
