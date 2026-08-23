import { invoke } from "@tauri-apps/api/core"
import { ref } from "vue"
import type { ServiceStatus } from "@/lib/types"

/**
 * 轻量 i18n：无框架依赖的字典 + 响应式 locale。
 * zh 为权威键集（MessageKey 由 zh 推导），en 缺键/多键在编译期即报错。
 * 切换语言经 set_locale 命令同步给 Rust（托盘菜单文案跟随）。
 */
export type Locale = "zh" | "en"

const STORAGE_KEY = "noterm.locale"

function stored(): Locale {
  try {
    const v = localStorage.getItem(STORAGE_KEY)
    if (v === "en" || v === "zh") return v
  } catch {
    /* 存储不可用（隐私模式等）——回退默认 */
  }
  return "zh"
}

/** 当前语言（模板/computed 中经 t() 读取即建立响应式依赖） */
export const locale = ref<Locale>(stored())

const zh = {
  common: {
    cancel: "取消",
    close: "关闭",
    copyFailed: "复制失败：{error}",
    delete: "删除",
    start: "启动",
    stop: "停止",
    restart: "重启",
    startFailedPrefix: "启动失败：{message}",
  },
  status: {
    starting: "正在启动",
    booting: "启动中",
    bootingVerb: "启动中…",
    running: "正常运行",
    stopped: "已停止",
    error: "无法启动",
    selected: "已选中 {n} 个",
  },
  list: {
    colName: "名称",
    colPath: "路径",
    colPort: "端口",
    colUptime: "时长",
    running: "运行中",
    ariaList: "项目列表",
    errorsOnlyHint: "只看无法启动的项目",
    showAll: "显示全部",
  },
  title: {
    backToGallery: "返回画廊",
    allProjects: "全部项目",
    count: "{n} 个项目 · {m} 个运行中",
    errorCount: "{n} 个无法启动",
    addProject: "添加项目（⌘N）",
    editProject: "编辑项目",
    more: "更多",
    search: "搜索",
    batchStart: "正在启动 {done}/{total}",
    batchStop: "正在停止 {done}/{total}",
  },
  picker: {
    title: "选择要导入的子项目",
    subtitle: "该目录不是可直接运行的项目，检测到以下子项目",
  },
  sidebar: {
    nav: "项目导航",
    projects: "项目",
    stacks: "技术栈",
    toggle: "显示或隐藏边栏",
    resize: "拖动调整宽度，双击复位",
  },
  menu: {
    createBlank: "空白新建",
    createOpen: "打开已有项目",
    settings: "设置",
    startAll: "全部启动",
    stopAll: "全部停止",
    switchToList: "列表视图",
    switchToGallery: "画廊视图",
  },
  app: {
    emptyTitle: "还没有项目",
    emptyDesc: "添加一个本地服务，NoTerm 会帮你盯着它：是否活着、怎么打开，一眼可见。",
    addProject: "添加项目",
    templates: "常用模板",
    noMatch: "没有匹配「{query}」的项目",
    dropHint: "松开以添加项目文件夹",
    actionFailed: "{action}失败：{error}",
    batchDone: "已{action} {ok}/{total} 个项目",
    allRunning: "所有项目都已在运行中",
    noneRunning: "当前没有运行中的项目",
    stopAllConfirmTitle: "停止全部 {n} 个运行中的项目？",
    stopAllConfirmBody: "将立即停止：{names}。未保存的数据可能丢失。",
    stopAllConfirm: "全部停止",
    clearSearch: "清除搜索",
    filterAll: "全部",
    slogan: "不用终端，也能运行。",
    logAdded: "已添加项目「{name}」",
    logUpdated: "已更新项目「{name}」",
    logRemoved: "项目已删除",
    logRemoveFailed: "删除失败：{error}",
    logEngineCheckFailed: "引擎自检失败：{error}",
    logDropMultiple: "一次只能添加一个项目文件夹",
    logDropNotDir: "请拖入项目文件夹",
  },
  card: {
    port: "端口",
    path: "路径",
    uptime: "运行",
    visit: "打开",
    retry: "重试启动",
    openDetail: "查看「{name}」详情",
    errorBrief: "启动失败了，点击查看详情",
  },
  detail: {
    secRuntime: "运行",
    secAccess: "访问",
    secLaunch: "启动配置",
    tabInfo: "信息",
    tabLogs: "日志",
    tabEnv: "环境变量",
    errorLabel: "错误",
    stacksLabel: "技术栈与标签",
    emptyEnv: "未配置环境变量",
    lastAttempt: "上次尝试 {time}",
    envShow: "显示环境变量值",
    envHide: "隐藏环境变量值",
    truncatedHint: "此处最多保留最近 200 条输出",
    tipUrlStopped: "服务未运行",
    tipStop: "停止",
    tipRestart: "重启",
    tipStart: "启动",
    tipOpenUrl: "打开访问入口",
    tipReveal: "在 Finder 中显示",
    tipCopyPath: "复制路径",
    tipEdit: "编辑配置",
    tipDelete: "删除项目",
    stopping: "正在停止…",
    basic: "基本信息",
    status: "状态",
    pid: "进程 ID",
    startedAt: "启动时间",
    uptime: "运行时间",
    port: "端口",
    path: "项目路径",
    command: "启动命令",
    url: "访问入口",
    env: "环境变量",
    clickCopy: "点击复制",
    copyLogs: "复制最近输出",
    manualUrlHint: "未识别到？手动填写访问入口",
    recentLogs: "最近输出",
    recentCount: "最近 {n} 条",
    matchCount: "{n} 条匹配",
    searchLogs: "搜索日志内容",
    noLogMatch: "没有匹配「{query}」的日志",
    noLogs: "暂无输出，启动服务后这里会有内容",
    errorHint: "服务出错，点开查看日志",
    deleteTitle: "删除「{name}」？",
    deleteBody: "运行中的服务会被先停止，项目配置将从列表移除，此操作不可撤销。",
    deleteConfirm: "确认删除",
    logOpenDirFailed: "打开目录失败：{error}",
    logOpenUrlFailed: "打开访问入口失败：{error}",
    railProbe: "访问体检",
    railProbeHint: "约 10 秒探测",
    railProbeNoUrl: "未配置访问入口，编辑后自动开始体检",
    railProbeWindow: "近 2 分钟",
    railProbeFails: "{n} 次失败",
    railResource: "资源 · 进程树",
    railResourceHint: "进程树合计 · 每 3 秒采样 · 条带为近 5 分钟",
    railTreeCount: "{n} 个进程",
    railEvents: "动态",
    railEventsHint: "操作与状态流水",
    railEventsMore: "展开更早 · {n} 条",
    railEventsLess: "收起",
    railCpu: "CPU",
    railMem: "内存",
    railPeak: "峰值",
    railIdle: "—",
    actorGui: "GUI",
    actorApi: "API",
    actorMcp: "MCP",
    actorSystem: "系统",
    actionStart: "启动",
    actionStop: "停止",
    actionRestart: "重启",
    actionCrash: "崩溃",
    actionExit: "退出",
    actionLearnUrl: "识别访问入口",
    actionAdopt: "接管运行中进程",
  },
  ctx: {
    openUrl: "打开",
    logs: "日志",
    edit: "编辑",
    copyPath: "复制路径",
    delete: "删除",
  },
  dialog: {
    addTitle: "添加项目",
    editTitle: "编辑项目",
    name: "项目名称",
    namePh: "例如：官网前端",
    noteLabel: "备注",
    notePh: "例如：tailr 后端服务",
    path: "项目路径",
    pathPh: "/Users/you/Projects/awesome-app",
    browse: "浏览",
    pickDir: "选择项目目录",
    deleteAsk: "确定要删除 {name} 吗？仅从 NoTerm 中移除它的配置，不会影响磁盘上的项目文件。",
    deleteAskMulti:
      "确定要删除这 {n} 个项目吗？仅从 NoTerm 中移除它们的配置，不会影响磁盘上的项目文件。",
    command: "启动命令",
    commandHint: "不清楚填什么？点「浏览」选择目录即可自动识别",
    commandPh: "npm run dev",
    envPh: "VITE_API=http://localhost:3000",
    detected: "已根据 {source} 识别，可修改",
    envLabel: "环境变量",
    envHint: "可选，每行 KEY=VALUE",
    tagsLabel: "标签",
    tagsHint: "可选，逗号分隔，用于分组与搜索",
    tagsPh: "前端, 官网",
    restartLabel: "崩溃自动重启",
    restartNever: "不重启",
    restartOnFailure: "失败时",
    restartAlways: "始终",
    urlLabel: "访问入口",
    urlHint: "可选，启动后点击「打开」用",
    save: "保存修改",
    add: "添加项目",
    saving: "保存中…",
    adding: "添加中…",
  },
  settings: {
    title: "设置",
    mcpInfo: "MCP 信息",
    port: "端口",
    token: "接入令牌",
    show: "显示",
    hide: "隐藏",
    copyPort: "复制端口",
    copyToken: "复制令牌",
    loadFailed: "读取失败：{error}",
    snippets: "接入配置",
    copySnippet: "复制配置",
    language: "语言 / Language",
    mcpExplain:
      "MCP 让 AI 助手（如 Claude Code）直接查看和启停本机服务：把下方配置复制进 AI 工具即可完成接入。",
  },
  logs: {
    all: "全部",
    out: "输出",
    err: "报错",
    clear: "清空",
    clearTitle: "清空日志？",
    clearBody: "将清除所有日志记录，此操作不可撤销。",
    clearConfirm: "清空",
    toBottom: "回到底部",
    empty: "启动服务后，输出会实时出现在这里",
  },
  errors: {
    nameRequired: "请填写项目名称",
    pathRequired: "请填写项目路径",
    commandRequired: "请填写启动命令",
    urlFormat: "访问入口需以 http:// 或 https:// 开头",
  },
} as const

export type MessageKey = {
  [K in keyof typeof zh]: `${K & string}.${keyof (typeof zh)[K] & string}`
}[keyof typeof zh]

/** en 与 zh 键集强制一致（缺键/多键编译期报错） */
const en: Record<MessageKey, string> = {
  "common.cancel": "Cancel",
  "common.close": "Close",
  "common.copyFailed": "Copy failed: {error}",
  "common.delete": "Delete",
  "common.start": "Start",
  "common.stop": "Stop",
  "common.restart": "Restart",
  "common.startFailedPrefix": "Failed to start: {message}",
  "status.starting": "Starting",
  "status.booting": "Starting",
  "status.bootingVerb": "Starting…",
  "status.running": "Running",
  "status.stopped": "Stopped",
  "status.error": "Error",
  "status.selected": "{n} selected",
  "title.backToGallery": "Back to gallery",
  "title.allProjects": "All projects",
  "title.count": "{n} projects · {m} running",
  "title.errorCount": "{n} failed",
  "title.addProject": "Add project (⌘N)",
  "title.editProject": "Edit project",
  "title.more": "More",
  "title.search": "Search",
  "title.batchStart": "Starting {done}/{total}",
  "title.batchStop": "Stopping {done}/{total}",
  "sidebar.nav": "Project navigation",
  "sidebar.projects": "Projects",
  "sidebar.stacks": "Stacks",
  "sidebar.toggle": "Toggle sidebar",
  "sidebar.resize": "Drag to resize, double-click to reset",
  "menu.createBlank": "New blank project",
  "menu.createOpen": "Open project",
  "menu.settings": "Settings",
  "menu.startAll": "Start all",
  "menu.stopAll": "Stop all",
  "menu.switchToList": "List view",
  "menu.switchToGallery": "Gallery view",
  "app.emptyTitle": "No projects yet",
  "app.emptyDesc":
    "Add a local service and NoTerm keeps watch for you: alive or not, and how to open it — at a glance.",
  "app.addProject": "Add project",
  "app.templates": "Common templates",
  "app.noMatch": 'No projects matching "{query}"',
  "app.dropHint": "Drop to add a project folder",
  "app.actionFailed": "{action} failed: {error}",
  "app.batchDone": "{action} {ok}/{total} projects",
  "app.allRunning": "All projects are already running",
  "app.noneRunning": "No projects are running",
  "app.stopAllConfirmTitle": "Stop all {n} running projects?",
  "app.stopAllConfirmBody": "About to stop: {names}. Unsaved data may be lost.",
  "app.stopAllConfirm": "Stop all",
  "app.clearSearch": "Clear search",
  "app.filterAll": "All",
  "app.slogan": "No terminal. Just run.",
  "app.logAdded": 'Added project "{name}"',
  "app.logUpdated": 'Updated project "{name}"',
  "app.logRemoved": "Project removed",
  "app.logRemoveFailed": "Remove failed: {error}",
  "app.logEngineCheckFailed": "Engine check failed: {error}",
  "app.logDropMultiple": "Only one project folder at a time",
  "app.logDropNotDir": "Please drop a project folder",
  "card.port": "Port",
  "card.path": "Path",
  "card.uptime": "Up",
  "card.visit": "Open",
  "card.retry": "Retry start",
  "card.openDetail": 'Open details of "{name}"',
  "card.errorBrief": "Failed to start — click for details",
  "detail.secRuntime": "Runtime",
  "detail.secAccess": "Access",
  "detail.secLaunch": "Launch config",
  "detail.tabInfo": "Info",
  "detail.tabLogs": "Logs",
  "detail.tabEnv": "Environment",
  "detail.errorLabel": "Error",
  "detail.stacksLabel": "Stacks & tags",
  "detail.emptyEnv": "No environment variables",
  "detail.lastAttempt": "Last attempt {time}",
  "detail.envShow": "Show env values",
  "detail.envHide": "Hide env values",
  "detail.truncatedHint": "Only the last 200 lines are kept here",
  "detail.tipUrlStopped": "Service not running",
  "detail.tipStop": "Stop",
  "detail.tipRestart": "Restart",
  "detail.tipStart": "Start",
  "detail.tipOpenUrl": "Open URL",
  "detail.tipReveal": "Reveal in Finder",
  "detail.tipCopyPath": "Copy path",
  "detail.tipEdit": "Edit config",
  "detail.tipDelete": "Delete project",
  "detail.stopping": "Stopping…",
  "detail.basic": "General",
  "detail.status": "Status",
  "detail.pid": "PID",
  "detail.startedAt": "Started",
  "detail.uptime": "Uptime",
  "detail.port": "Port",
  "list.colName": "Name",
  "list.colPath": "Path",
  "list.colPort": "Port",
  "list.colUptime": "Uptime",
  "list.running": "Running",
  "list.ariaList": "Project list",
  "list.errorsOnlyHint": "Show only failed projects",
  "list.showAll": "Show all",
  "detail.path": "Path",
  "detail.command": "Command",
  "detail.url": "URL",
  "detail.env": "Env",
  "detail.clickCopy": "Click to copy",
  "detail.copyLogs": "Copy recent output",
  "detail.manualUrlHint": "Not detected? Set the URL manually",
  "detail.recentLogs": "Recent output",
  "detail.recentCount": "last {n}",
  "detail.matchCount": "{n} matches",
  "detail.searchLogs": "Filter logs",
  "detail.noLogMatch": 'No logs matching "{query}"',
  "detail.noLogs": "No output yet — it will appear here once the service starts",
  "detail.errorHint": "Service failed — click to view logs",
  "detail.deleteTitle": 'Delete "{name}"?',
  "detail.deleteBody":
    "A running service will be stopped first. The project will be removed from the list. This cannot be undone.",
  "detail.deleteConfirm": "Delete",
  "detail.logOpenDirFailed": "Failed to open folder: {error}",
  "detail.logOpenUrlFailed": "Failed to open URL: {error}",
  "detail.railProbe": "Access check",
  "detail.railProbeHint": "probed every ~10s",
  "detail.railProbeNoUrl": "No access URL configured; add one to start checks",
  "detail.railProbeWindow": "last 2 min",
  "detail.railProbeFails": "{n} failed",
  "detail.railResource": "Resources · Process tree",
  "detail.railResourceHint": "tree total · 3s sampling · strip = last 5 min",
  "detail.railTreeCount": "{n} processes",
  "detail.railEvents": "Activity",
  "detail.railEventsHint": "actions & state changes",
  "detail.railEventsMore": "Show {n} earlier",
  "detail.railEventsLess": "Show less",
  "detail.railCpu": "CPU",
  "detail.railMem": "Memory",
  "detail.railPeak": "peak",
  "detail.railIdle": "—",
  "detail.actorGui": "GUI",
  "detail.actorApi": "API",
  "detail.actorMcp": "MCP",
  "detail.actorSystem": "System",
  "detail.actionStart": "Start",
  "detail.actionStop": "Stop",
  "detail.actionRestart": "Restart",
  "detail.actionCrash": "Crashed",
  "detail.actionExit": "Exited",
  "detail.actionLearnUrl": "Learned access URL",
  "detail.actionAdopt": "Adopted running process",
  "ctx.openUrl": "Open",
  "ctx.logs": "Logs",
  "ctx.edit": "Edit",
  "ctx.copyPath": "Copy path",
  "ctx.delete": "Delete",
  "dialog.addTitle": "Add project",
  "dialog.editTitle": "Edit project",
  "dialog.name": "Name",
  "dialog.namePh": "e.g. Marketing site",
  "dialog.noteLabel": "Note",
  "dialog.notePh": "e.g. tailr backend service",
  "dialog.path": "Path",
  "dialog.pathPh": "/Users/you/Projects/awesome-app",
  "dialog.browse": "Browse",
  "dialog.pickDir": "Choose project folder",
  "dialog.deleteAsk":
    "Delete {name}? This only removes its configuration from NoTerm — your files on disk won't be touched.",
  "dialog.deleteAskMulti":
    "Delete these {n} projects? This only removes their configurations from NoTerm — your files on disk won't be touched.",
  "picker.title": "Pick a sub-project to import",
  "picker.subtitle": "This folder isn't a runnable project itself — detected sub-projects below",
  "dialog.command": "Start command",
  "dialog.commandHint": "Not sure? Click Browse and NoTerm detects it from the project folder",
  "dialog.commandPh": "npm run dev",
  "dialog.envPh": "VITE_API=http://localhost:3000",
  "dialog.detected": "Detected from {source} — editable",
  "dialog.envLabel": "Env",
  "dialog.envHint": "Optional, KEY=VALUE per line",
  "dialog.tagsLabel": "Tags",
  "dialog.tagsHint": "Optional, comma-separated, for grouping & search",
  "dialog.tagsPh": "frontend, website",
  "dialog.restartLabel": "Auto-restart on crash",
  "dialog.restartNever": "Never",
  "dialog.restartOnFailure": "On failure",
  "dialog.restartAlways": "Always",
  "dialog.urlLabel": "URL",
  "dialog.urlHint": 'Optional — click "Open" after the service starts',
  "dialog.save": "Save changes",
  "dialog.add": "Add project",
  "dialog.saving": "Saving…",
  "dialog.adding": "Adding…",
  "settings.title": "Settings",
  "settings.mcpInfo": "MCP info",
  "settings.port": "Port",
  "settings.token": "Access token",
  "settings.show": "Show",
  "settings.hide": "Hide",
  "settings.copyPort": "Copy port",
  "settings.copyToken": "Copy token",
  "settings.loadFailed": "Failed to load: {error}",
  "settings.snippets": "Integration",
  "settings.copySnippet": "Copy config",
  "settings.language": "语言 / Language",
  "settings.mcpExplain":
    "MCP lets AI assistants (e.g. Claude Code) view and control local services. Copy the config below into your AI tool to connect.",
  "logs.all": "All",
  "logs.out": "Output",
  "logs.err": "Errors",
  "logs.clear": "Clear",
  "logs.clearTitle": "Clear logs?",
  "logs.clearBody": "All log entries will be removed. This cannot be undone.",
  "logs.clearConfirm": "Clear",
  "logs.toBottom": "Back to bottom",
  "logs.empty": "Output appears here in real time once a service is running",
  "errors.nameRequired": "Name is required",
  "errors.pathRequired": "Path is required",
  "errors.commandRequired": "Command is required",
  "errors.urlFormat": "URL must start with http:// or https://",
}

const DICTS: Record<Locale, Record<string, string>> = { zh: flatten(zh), en }

/** 测试辅助：扁平化后的 zh/en 字典（键集一致性另由 en 的类型标注在编译期保证） */
export const __dicts = DICTS

/** 嵌套字典 → "a.b.c" 扁平表（zh 仅供键推导与扁平化，en 直接写成扁平表） */
function flatten(node: Record<string, unknown>, prefix = ""): Record<string, string> {
  const out: Record<string, string> = {}
  for (const [k, v] of Object.entries(node)) {
    const key = prefix ? `${prefix}.${k}` : k
    if (typeof v === "string") out[key] = v
    else Object.assign(out, flatten(v as Record<string, unknown>, key))
  }
  return out
}

/** 字典翻译；{name} 形式参数插值。键类型由 zh 字典推导，拼错编译期报错 */
export function t(key: MessageKey, params?: Record<string, string | number>): string {
  let text = DICTS[locale.value][key] ?? key
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      text = text.replaceAll(`{${k}}`, String(v))
    }
  }
  return text
}

/** 人话状态文案（对应 Rust ServiceStatus::human_label 的本地化版本） */
export function statusLabel(status: ServiceStatus): string {
  return t(`status.${status}`)
}

/** set_locale 同步封装：非 Tauri 环境（单测/浏览器直开）静默失败 */
function syncLocaleToRust(next: Locale): void {
  try {
    invoke("set_locale", { locale: next }).catch(() => {})
  } catch {
    /* invoke 同步抛错（__TAURI_INTERNALS__ 缺失） */
  }
}

/** 切换语言：本地持久化 + 同步 Rust（托盘菜单文案）；非 Tauri 环境静默失败 */
export function setLocale(next: Locale): void {
  locale.value = next
  try {
    localStorage.setItem(STORAGE_KEY, next)
  } catch {
    /* 存储不可用 */
  }
  syncLocaleToRust(next)
}

/** 应用启动时把已持久化的 locale 同步给 Rust 一次（托盘文案跨进程一致） */
export function initI18n(): void {
  syncLocaleToRust(locale.value)
}
