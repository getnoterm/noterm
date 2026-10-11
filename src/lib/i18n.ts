import { invoke } from "@tauri-apps/api/core"
import { emit, listen } from "@tauri-apps/api/event"
import { ref } from "vue"
import type { FailReason, ServiceState, ServiceStatus } from "@/lib/types"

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
    openInTerminal: "在终端中打开",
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
    domainSwitch: "切换内容域",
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
    localTools: "本地工具",
    localToolsJump: "打开工具 {name} 的详情",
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
    menuDelete: "删除…",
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
    tagsHint: "可选，用于分组与搜索",
    tagsPh: "输入标签，回车确认",
    tagsRemove: "移除标签 {tag}",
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
    paneGeneral: "通用",
    paneTerminal: "终端",
    paneAi: "MCP 与集成",
    mcpInfo: "MCP 信息",
    port: "端口",
    token: "接入令牌",
    show: "显示",
    hide: "隐藏",
    copyPort: "复制端口",
    copyToken: "复制令牌",
    loadFailed: "读取失败：{error}",
    snippets: "接入配置",
    mcpBinPending: "MCP 组件尚未就位——重启 NoTerm 后这里会出现各 AI 工具的接入配置",
    copySnippet: "复制配置",
    language: "语言 / Language",
    terminal: "终端 / Terminal",
    terminalTip: "项目与工具的「在终端中打开」动作使用的默认终端；选项为本机检测到的已安装终端。",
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
    // 引擎命令层错误码（CmdError.code；display 文案随界面语言）
    projectNotFound: "项目不存在：{detail}",
    projectExists: "项目 id 已存在：{detail}",
    alreadyRunning: "服务已在运行",
    notRunning: "服务未在运行",
    starting: "服务正在启动中，请稍候",
    spawnFailed: "启动失败：{detail}，请检查路径与命令是否正确",
    ioError: "IO 错误：{detail}",
    configError: "配置解析错误：{detail}",
    internal: "{detail}",
  },
  // 服务失败归因码（引擎 FailReason → 前端文案；码表见 types.rs）
  failReason: {
    portInUse: "端口已被其他程序占用，可能有另一个实例在运行",
    missingDependency: "缺少依赖包，尝试重新安装依赖（如 npm install）",
    commandNotFound: "命令不存在，请检查启动命令是否拼写正确",
    pathNotFound: "命令或文件不存在，请检查启动命令与路径",
    permissionDenied: "权限不足，检查文件是否可执行（chmod +x）",
    unexpectedExit: "进程意外退出",
    spawnFailed: "无法启动",
    repeatedExit: "服务反复自行退出，已停止自动重启",
    crashLoop: "连续快速崩溃 {attempts} 次，已停止自动重启",
  },
  cli: {
    sectionTools: "工具",
    navAll: "全部工具",
    navUpdatable: "可更新",
    navAgents: "Agents",
    sources: "来源",
    srcHomebrew: "Homebrew",
    srcNpm: "npm",
    srcPnpm: "pnpm",
    srcBun: "Bun",
    srcCargo: "Cargo",
    srcPipx: "pipx",
    srcGo: "Go",
    srcNpx: "npx",
    srcStandalone: "独立安装",
    srcUnknown: "未知来源",
    noBinaryPackage: "—（独立二进制）",
    noMatch: "没有匹配「{query}」的工具",
    ariaList: "工具列表",
    statusUpdate: "有新版本",
    statusLatest: "已是最新",
    statusUnchecked: "未检查更新",
    statusIgnored: "已忽略更新",
    attribAgent: "{agent} 装的",
    attribMine: "你装的",
    installerManual: "手动安装",
    installerAi: "AI",
    installerUnknown: "不确定",
    attribUnknown: "未知",
    attribDetailAgent: "{agent} 上报安装",
    attribDetailInferred: "据安装记录推断",
    attribDetailMine: "你标记为手动安装",
    attribDetailManualAi: "你标记为 AI 安装",
    attribEditHint: "点击修正归因",
    installedOn: "{when}安装",
    relToday: "今天",
    relYesterday: "昨天",
    relDaysAgo: "{n} 天前",
    relDate: "{m} 月 {d} 日",
    relDateYear: "{y} 年 {m} 月 {d} 日",
    checkUpdates: "检查更新",
    checking: "检测中…",
    helpManual: "帮助手册",
    helpFetching: "拉取中…",
    helpUnavailable: "没有可用的帮助输出（工具可能不支持 --help，或启动了交互界面）",
    actionLogTitle: "动作输出",
    actionFailed: "失败",
    updating: "更新中…",
    updateTo: "更新到 {version}",
    copyInstallCmd: "复制安装命令",
    checkAllUpdates: "检查全部更新（联网查询 npm / crates.io / Homebrew / git 仓库）",
    checkFailed: "检查更新失败",
    rescan: "重新扫描",
    scanning: "正在扫描…",
    scanningHint: "首次扫描需要几秒；PATH 里已装的 CLI 工具会自动出现",
    ignoreUpdates: "忽略更新检查",
    update: "更新",
    uninstall: "卸载",
    uninstallMenu: "卸载…",
    registryPage: "注册表页面",
    helpOnDemand: "按需执行 --help",
    cmdCard: "常用指令",
    cmdInstall: "安装",
    cmdUpgrade: "升级",
    cmdUninstall: "卸载",
    cmdCheck: "检查",
    cmdSelfUpdate: "升级",
    cmdReinstall: "重装",
    checkResult: "检查结果：{result}",
    infoCheckCmd: "检查命令",
    infoUpdateCmd: "升级命令",
    checkCmdHint: "添加检查命令（可从工具文档或 --help 中查询）",
    updateCmdHint: "添加升级命令（可从工具文档或 --help 中查询）",
    infoRepo: "版本来源仓库",
    repoHint: "添加仓库地址（如 github.com/owner/repo）",
    repoInvalid: "无法识别的仓库地址，需要 host/owner/repo 形式",
    viewReleases: "查看 releases",
    uninstallTitle: "卸载 {name}？",
    uninstallBody: "将通过包管理器卸载 {pkg}，其提供的全部命令都会从系统中移除。此操作不可撤销。",
    removeMenu: "删除工具…",
    removeTitle: "删除 {name}？",
    removeBody: "将把可执行文件移到废纸篓（可从废纸篓恢复），清单条目会一并移除。",
    removeConfirm: "移到废纸篓",
    removeAction: "删除",
    removing: "删除中…",
    repoNoResult: "绑定后未查到版本：仓库地址可能不对，或仓库没有版本 tag",
    unignoreUpdates: "取消忽略",
    pin: "置顶",
    unpin: "取消置顶",
    revealInFinder: "在 Finder 中显示",
    copyPath: "复制路径",
    noteHint: "添加备注",
    notePlaceholder: "如：公司内部发布工具",
    infoSource: "来源",
    infoPackage: "包名",
    infoPath: "可执行文件",
    infoVersion: "版本",
    infoInstalled: "安装于",
    infoAttrib: "安装归因",
    infoNote: "备注",
    infoBins: "包含命令",
    binsCount: "{n} 个命令",
    binsHint: "含 {n} 个命令",
    viewRegistry: "在 {source} 查看",
    emptyTitle: "PATH 中未发现命令行工具",
    attrFixTitle: "修正安装归因",
    attrFixDesc:
      "自动归因来自安装记录推断与 Agent 上报，可能不准。你确认的结果优先，且不会被自动改写。",
    attrMine: "我手动装的",
    attrMineDesc: "安装命令是我自己执行的",
    attrAi: "AI 装的",
    attrAiDesc: "某个 Agent 替我安装",
    attrAgentName: "哪个 Agent（可选）",
    attrAgentPlaceholder: "如 Claude Code、Codex",
    attrUnknown: "不确定",
    attrUnknownDesc: "清除归因，显示为未知",
    save: "保存",
    colName: "名称",
    colSource: "来源",
    colVersion: "版本",
    colInstaller: "安装者",
    statusCount: "{n} 个工具 · {m} 个可更新",
    versionUnknown: "版本未知",
    notChecked: "未检查",
    latestUnknown: "未知",
    emptyHint: "安装 CLI 后会自动出现在这里",
    infoLicense: "许可证",
    infoFileSize: "文件大小",
    infoCodeSigned: "代码签名",
    infoAgentConfidence: "识别方式",
    agentConfManual: "人工标记",
    agentConfKnown: "内置名录",
    infoLoginState: "登录态",
    loggedIn: "已登录",
    loggedOut: "未登录",
    mcpMounts: "MCP 挂载",
    mcpEmpty: "未挂载任何 MCP server",
    mcpNoterm: "已接入 NoTerm",
    codeSigned: "已签名",
    codeUnsigned: "未签名",
    markAsAgent: "标记为 Agent",
    markAsTool: "标记为普通工具",
    clearAgentMark: "恢复自动识别",
    installedByAgent: "由此 Agent 安装的工具",
    installedByEmpty: "暂无安装记录",
    attribViewAgent: "查看该 Agent",
    usedByTitle: "被项目使用",
    usedByJump: "打开项目 {name} 的详情",
    versionHistory: "版本历史",
    tlCurrent: "当前安装",
    tlLatest: "最新",
    tlSummarySource: "摘要来自 GitHub Releases",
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
  "common.openInTerminal": "Open in Terminal",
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
  "sidebar.domainSwitch": "Switch domain",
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
  "detail.localTools": "Local tools",
  "detail.localToolsJump": "Open tool {name} details",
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
  "detail.menuDelete": "Delete…",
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
  "dialog.tagsHint": "Optional, for grouping & search",
  "dialog.tagsPh": "Type a tag and press Enter",
  "dialog.tagsRemove": "Remove tag {tag}",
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
  "settings.paneGeneral": "General",
  "settings.paneTerminal": "Terminal",
  "settings.paneAi": "MCP & Integration",
  "settings.mcpInfo": "MCP info",
  "settings.port": "Port",
  "settings.token": "Access token",
  "settings.show": "Show",
  "settings.hide": "Hide",
  "settings.copyPort": "Copy port",
  "settings.copyToken": "Copy token",
  "settings.loadFailed": "Failed to load: {error}",
  "settings.snippets": "Integration",
  "settings.mcpBinPending":
    "The MCP component is not staged yet — restart NoTerm and integration snippets will appear here",
  "settings.copySnippet": "Copy config",
  "settings.language": "语言 / Language",
  "settings.terminal": "终端 / Terminal",
  "settings.terminalTip":
    'Default terminal for the "Open in Terminal" action on projects and tools; options are terminals detected on this machine.',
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
  "errors.projectNotFound": "Project not found: {detail}",
  "errors.projectExists": "Project id already exists: {detail}",
  "errors.alreadyRunning": "Service is already running",
  "errors.notRunning": "Service is not running",
  "errors.starting": "Service is starting, please wait",
  "errors.spawnFailed": "Failed to start: {detail} — check the path and command",
  "errors.ioError": "IO error: {detail}",
  "errors.configError": "Config parse error: {detail}",
  "errors.internal": "{detail}",
  "failReason.portInUse": "Port is already in use — another instance may be running",
  "failReason.missingDependency": "Missing dependencies — try reinstalling them (e.g. npm install)",
  "failReason.commandNotFound": "Command not found — check the start command for typos",
  "failReason.pathNotFound": "Command or file not found — check the start command and path",
  "failReason.permissionDenied": "Permission denied — make the file executable (chmod +x)",
  "failReason.unexpectedExit": "Process exited unexpectedly",
  "failReason.spawnFailed": "Failed to start",
  "failReason.repeatedExit": "Service keeps exiting on its own — auto-restart gave up",
  "failReason.crashLoop": "Crashed {attempts} times in quick succession — auto-restart gave up",
  "cli.sectionTools": "Tools",
  "cli.navAll": "All tools",
  "cli.navUpdatable": "Updatable",
  "cli.navAgents": "Agents",
  "cli.sources": "Sources",
  "cli.srcHomebrew": "Homebrew",
  "cli.srcNpm": "npm",
  "cli.srcPnpm": "pnpm",
  "cli.srcBun": "Bun",
  "cli.srcCargo": "Cargo",
  "cli.srcPipx": "pipx",
  "cli.srcGo": "Go",
  "cli.srcNpx": "npx",
  "cli.srcStandalone": "Standalone install",
  "cli.srcUnknown": "Unknown source",
  "cli.noBinaryPackage": "— (standalone binary)",
  "cli.noMatch": 'No tools matching "{query}"',
  "cli.ariaList": "Tool list",
  "cli.statusUpdate": "Update available",
  "cli.statusLatest": "Up to date",
  "cli.statusUnchecked": "Not checked",
  "cli.statusIgnored": "Updates ignored",
  "cli.attribAgent": "Installed by {agent}",
  "cli.attribMine": "Installed by you",
  "cli.installerManual": "Manual install",
  "cli.installerAi": "AI",
  "cli.installerUnknown": "Uncertain",
  "cli.attribUnknown": "Unknown",
  "cli.attribDetailAgent": "Reported by {agent}",
  "cli.attribDetailInferred": "Per install records",
  "cli.attribDetailMine": "You marked it as manual",
  "cli.attribDetailManualAi": "You marked it as AI-installed",
  "cli.attribEditHint": "Click to correct attribution",
  "cli.installedOn": "Installed {when}",
  "cli.relToday": "today",
  "cli.relYesterday": "yesterday",
  "cli.relDaysAgo": "{n} days ago",
  "cli.relDate": "{m}/{d}",
  "cli.relDateYear": "{m}/{d}/{y}",
  "cli.checkUpdates": "Check for updates",
  "cli.checking": "Checking…",
  "cli.helpManual": "Help manual",
  "cli.helpFetching": "Fetching…",
  "cli.helpUnavailable": "No help output available (the tool may not support --help)",
  "cli.actionLogTitle": "Action output",
  "cli.actionFailed": "Failed",
  "cli.updating": "Updating…",
  "cli.updateTo": "Update to {version}",
  "cli.copyInstallCmd": "Copy install command",
  "cli.checkAllUpdates": "Check all updates (queries npm / crates.io / Homebrew / git repos)",
  "cli.checkFailed": "Failed to check for updates",
  "cli.rescan": "Rescan",
  "cli.scanning": "Scanning…",
  "cli.scanningHint": "The first scan takes a few seconds; installed CLIs appear automatically",
  "cli.ignoreUpdates": "Ignore updates",
  "cli.update": "Update",
  "cli.uninstall": "Uninstall",
  "cli.uninstallMenu": "Uninstall…",
  "cli.registryPage": "Registry page",
  "cli.helpOnDemand": "runs --help on demand",
  "cli.cmdCard": "Commands",
  "cli.cmdInstall": "Install",
  "cli.cmdUpgrade": "Upgrade",
  "cli.cmdUninstall": "Uninstall",
  "cli.cmdCheck": "Check",
  "cli.cmdSelfUpdate": "Upgrade",
  "cli.cmdReinstall": "Reinstall",
  "cli.checkResult": "Check result: {result}",
  "cli.infoCheckCmd": "Check command",
  "cli.infoUpdateCmd": "Update command",
  "cli.checkCmdHint": "Add check command (find it in the tool's docs or --help)",
  "cli.updateCmdHint": "Add update command (find it in the tool's docs or --help)",
  "cli.infoRepo": "Version source repo",
  "cli.repoHint": "Add repo (e.g. github.com/owner/repo)",
  "cli.repoInvalid": "Unrecognized repo address; expected host/owner/repo",
  "cli.viewReleases": "View releases",
  "cli.uninstallTitle": "Uninstall {name}?",
  "cli.uninstallBody":
    "This will uninstall {pkg} through its package manager; every command it provides will be removed from the system. This cannot be undone.",
  "cli.removeMenu": "Delete Tool…",
  "cli.removeTitle": "Delete {name}?",
  "cli.removeBody":
    "Moves the executable to the Trash (you can restore it from there); its list entry is removed as well.",
  "cli.removeConfirm": "Move to Trash",
  "cli.removeAction": "Delete",
  "cli.removing": "Deleting…",
  "cli.repoNoResult":
    "No version found after binding: the repo address may be wrong, or the repo has no version tags",
  "cli.unignoreUpdates": "Unignore",
  "cli.pin": "Pin",
  "cli.unpin": "Unpin",
  "cli.revealInFinder": "Reveal in Finder",
  "cli.copyPath": "Copy path",
  "cli.noteHint": "Add note",
  "cli.notePlaceholder": "e.g. internal release tool",
  "cli.infoSource": "Source",
  "cli.infoPackage": "Package",
  "cli.infoPath": "Executable",
  "cli.infoVersion": "Version",
  "cli.infoInstalled": "Installed",
  "cli.infoAttrib": "Installed by",
  "cli.infoNote": "Note",
  "cli.infoBins": "Commands",
  "cli.binsCount": "{n} commands",
  "cli.binsHint": "{n} commands",
  "cli.viewRegistry": "View on {source}",
  "cli.emptyTitle": "No CLI tools found in PATH",
  "cli.attrFixTitle": "Correct install attribution",
  "cli.attrFixDesc":
    "Automatic attribution comes from install records and agent reports, and may be wrong. Your correction wins and is never overwritten.",
  "cli.attrMine": "I installed it",
  "cli.attrMineDesc": "I ran the install command myself",
  "cli.attrAi": "AI installed it",
  "cli.attrAiDesc": "An agent installed it for me",
  "cli.attrAgentName": "Which agent (optional)",
  "cli.attrAgentPlaceholder": "e.g. Claude Code, Codex",
  "cli.attrUnknown": "Not sure",
  "cli.attrUnknownDesc": "Clear attribution back to unknown",
  "cli.save": "Save",
  "cli.colName": "Name",
  "cli.colSource": "Source",
  "cli.colVersion": "Version",
  "cli.colInstaller": "Installer",
  "cli.statusCount": "{n} tools · {m} updatable",
  "cli.versionUnknown": "Version unknown",
  "cli.notChecked": "Not checked",
  "cli.latestUnknown": "Unknown",
  "cli.emptyHint": "Installed CLIs will appear here automatically",
  "cli.infoLicense": "License",
  "cli.infoFileSize": "File size",
  "cli.infoCodeSigned": "Code signing",
  "cli.infoAgentConfidence": "Detection",
  "cli.agentConfManual": "Manual mark",
  "cli.agentConfKnown": "Built-in registry",
  "cli.infoLoginState": "Sign-in",
  "cli.loggedIn": "Signed in",
  "cli.loggedOut": "Signed out",
  "cli.mcpMounts": "MCP servers",
  "cli.mcpEmpty": "No MCP servers mounted",
  "cli.mcpNoterm": "NoTerm connected",
  "cli.codeSigned": "Signed",
  "cli.codeUnsigned": "Unsigned",
  "cli.markAsAgent": "Mark as agent",
  "cli.markAsTool": "Mark as regular tool",
  "cli.clearAgentMark": "Restore auto detection",
  "cli.installedByAgent": "Tools installed by this agent",
  "cli.installedByEmpty": "No install records yet",
  "cli.attribViewAgent": "View this agent",
  "cli.usedByTitle": "Used by projects",
  "cli.usedByJump": "Open project {name} details",
  "cli.versionHistory": "Version history",
  "cli.tlCurrent": "Current",
  "cli.tlLatest": "Latest",
  "cli.tlSummarySource": "Summaries from GitHub Releases",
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

/** 归因码 → i18n 键段（引擎 snake_case → 词典 camelCase） */
const FAIL_REASON_KEY: Record<
  Exclude<FailReason, { crash_loop: { attempts: number } }>,
  | "portInUse"
  | "missingDependency"
  | "commandNotFound"
  | "pathNotFound"
  | "permissionDenied"
  | "unexpectedExit"
  | "spawnFailed"
  | "repeatedExit"
> = {
  port_in_use: "portInUse",
  missing_dependency: "missingDependency",
  command_not_found: "commandNotFound",
  path_not_found: "pathNotFound",
  permission_denied: "permissionDenied",
  unexpected_exit: "unexpectedExit",
  spawn_failed: "spawnFailed",
  repeated_exit: "repeatedExit",
}

/** 失败归因的人话文案：按 fail_reason 码本地化，技术细节（exit code /
 *  OS 错误原文）按语言习惯以括号缀尾。无码时回落原始 message（旧快照兼容） */
export function failReasonText(
  state: Pick<ServiceState, "fail_reason" | "message">,
  opts?: { withDetail?: boolean },
): string | null {
  const fr = state.fail_reason
  if (!fr) return state.message ?? null
  const key = typeof fr === "string" ? FAIL_REASON_KEY[fr] : "crashLoop"
  const params = typeof fr === "string" ? undefined : { attempts: fr.crash_loop.attempts }
  const text = t(`failReason.${key}`, params)
  const detail = state.message
  if (!detail || opts?.withDetail === false) return text
  return locale.value === "en" ? `${text} (${detail})` : `${text}（${detail}）`
}

/** 命令层错误（CmdError {code, detail}）→ 人话：按 errors.<code> 本地化，
 *  未知码/旧字符串原样回落（日志通道与技术细节不做翻译） */
export function tError(e: unknown): string {
  if (e && typeof e === "object" && "code" in e) {
    const { code, detail } = e as { code: string; detail?: string }
    // 引擎码是 snake_case，词典键是 camelCase，此处转换
    const camel = code.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase())
    const key = `errors.${camel}`
    if (key in DICTS[locale.value]) {
      return t(key as MessageKey, { detail: detail ?? "" })
    }
    return detail || code
  }
  return typeof e === "string" ? e : String(e)
}

/** set_locale 同步封装：非 Tauri 环境（单测/浏览器直开）静默失败 */
function syncLocaleToRust(next: Locale): void {
  try {
    invoke("set_locale", { locale: next }).catch(() => {})
  } catch {
    /* invoke 同步抛错（__TAURI_INTERNALS__ 缺失） */
  }
}

/** 跨窗口广播封装：主/设置两个 webview 是隔离的 JS 上下文，语言切换必须
 *  经事件互相跟随（localStorage 同源共享只管下次启动，事件管即时性）；
 *  非 Tauri 环境静默失败 */
function broadcastLocale(next: Locale): void {
  try {
    void emit("locale-changed", next).catch(() => {})
  } catch {
    /* __TAURI_INTERNALS__ 缺失（emit 同步抛错） */
  }
}

/** 就地生效（持久化 + 响应式更新），不带副作用——跨窗口跟随的接收端用它，
 *  避免事件回环（本窗口 setLocale 广播 → 对面收到只 apply 不再广播） */
function applyLocale(next: Locale): void {
  locale.value = next
  try {
    localStorage.setItem(STORAGE_KEY, next)
  } catch {
    /* 存储不可用 */
  }
}

/** 切换语言：本地持久化 + 同步 Rust（托盘菜单文案）+ 广播所有窗口；
 *  非 Tauri 环境静默失败 */
export function setLocale(next: Locale): void {
  applyLocale(next)
  syncLocaleToRust(next)
  broadcastLocale(next)
}

/** 应用启动时的语言对账 + 跨窗口跟随订阅。权威源是 Rust 侧持久化的
 *  locale 文件（菜单栏/托盘同一来源）：启动读回对齐，localStorage 只是
 *  首绘缓存、分叉时以后端为准并回写——此前是前端反向推给 Rust，两个
 *  权威各说各话，界面与菜单语言会永久分叉（2026-10-11 实录）。
 *  非 Tauri 环境维持 localStorage 值 */
export async function initI18n(): Promise<void> {
  try {
    const saved = await invoke<string>("get_locale")
    if ((saved === "zh" || saved === "en") && saved !== locale.value) {
      applyLocale(saved)
    }
  } catch {
    /* __TAURI_INTERNALS__ 缺失（单测/浏览器直开）或命令失败：维持现值 */
  }
  // 跨窗口语言跟随（设置窗口切语言 → 主窗口即时生效，反向亦然）
  try {
    void listen<Locale>("locale-changed", (e) => {
      if ((e.payload === "zh" || e.payload === "en") && e.payload !== locale.value) {
        applyLocale(e.payload)
      }
    }).catch(() => {})
  } catch {
    /* __TAURI_INTERNALS__ 缺失（单测/浏览器直开） */
  }
}
