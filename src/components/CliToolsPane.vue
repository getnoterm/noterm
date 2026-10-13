<script setup lang="ts">
/**
 * CLI 工具清单视图（模块 G 一期）：自包含容器——网格/列表、详情、
 * 归因修正 sheet 全部内聚，不与项目画廊共享 selection/焦点状态（App.vue
 * 是巨石 + 焦点链四坑，工具域必须独立成盒，见架构设计文档）。
 *
 * Agent 语义在工具域内呈现（2026-09-29 IA 收敛：独立 Agents 域取消）——
 * 识别为 Agent 的工具在详情里追加「由此 Agent 安装的工具」反向索引
 * （归因数据的查询侧呈现），侧栏「Agents」分组（ProjectSidebar）承载
 * 名录导航，条目点击经 openAgentDetail 落到同一详情。共用一套卡片/列表/
 * 详情解剖（data-parity 锚点自然对齐）。
 *
 * 状态文案与人话原则见产品设计文档 §五；归因展示分级——列表只显高置信，
 * 推断/未知退到详情页。卡片↔详情走 View Transitions 形变（对齐项目画廊
 * 的编排契约，锚点类 .vt-cli-card 见 style.css）。
 *
 * v6 详情页模式（2026-09-29 迁移定稿，参照 docs/design/v6/tools-agents.html）：
 * 页头 dheadrow 左列身份 + 右上动作行（对象级高频：更新/检查/Finder，
 * 图标+文字双编码）；信息块 fgrid（标签上值下两列网格，style.css 两域共用）；
 * 右栏 410px=主栏 4:3（动作输出/常用指令/帮助手册折叠卡）；TitleBar 详情态只留
 * 返回/域分段/置顶 + ⋯（低频/破坏性/因状态而异）。
 */
import {
  ArrowDownToLine,
  ChevronDown,
  ChevronRight,
  Folder,
  Loader2,
  Package,
  Pin,
  RefreshCw,
  Sparkles,
  Wrench,
  X,
} from "@lucide/vue"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, nextTick, onBeforeUnmount, onMounted, onUnmounted, ref, watch } from "vue"
// 模板运行时组件引用（值导入）：Biome 看不到 .vue 模板用法，此导入一旦被"优化"成
// type 导入，<CliAttrFixSheet> 会静默渲染为空（AGENTS.md 已知坑，App.vue 同款）。
// 此条原是 biome-ignore 抑制，当前 Biome 版本不再对该行报警（抑制注释反成 unused
// 警告故拆除），但约束依然成立：禁止改回 type 导入
import CliAttrFixSheet from "@/components/CliAttrFixSheet.vue"
import ConfirmDialog from "@/components/ConfirmDialog.vue"
import type { UpdateAllBarModel } from "@/components/UpdateAllBar.vue"
// UpdateAllBar 同为模板运行时组件引用（值导入纪律见上：<UpdateAllBar> 被优化成
// type 导入会静默渲染为空）
import UpdateAllBar from "@/components/UpdateAllBar.vue"
import { agentNameMatches } from "@/lib/agentMatch"
import { cliSourceGroupTag, cliSourceMeta } from "@/lib/cliSources"
import type {
  AgentConfidence,
  CliEntry,
  CliStatus,
  CliTool,
  CliUserPatch,
  UsedByProject,
  VersionPoint,
} from "@/lib/cliTypes"
import { api } from "@/lib/commands"
import { locale, type MessageKey, t, tError } from "@/lib/i18n"
import { type NativeMenuEntry, popupNativeMenu } from "@/lib/nativeMenu"
import { openExternal, revealInFinder } from "@/lib/opener"
import {
  runUpdateAllSerial,
  toUpdateAllItem,
  type UpdateAllItem,
  type UpdateAllOutcome,
  updateAllBatch,
} from "@/lib/updateAll"
import { useGallerySelection } from "@/lib/useGallerySelection"
import { withViewTransition } from "@/lib/vt"
import { useCliToolsStore } from "@/stores/clitools"
import { useToastsStore } from "@/stores/toasts"

const props = defineProps<{
  /** 工具栏搜索词（TitleBar 全局搜索下传；按名称/包名/备注过滤） */
  search: string
  /** 侧栏筛选：all | updatable | ai | src:<tag> */
  filter: string
  /** 视图形态（复用 TitleBar 的全局卡片/列表切换） */
  viewForm: "card" | "list"
}>()

/** TitleBar 详情语境（2026-09-29 v6 动作归位后收敛）：对象级高频动作已迁入
 *  本组件页头动作行，TitleBar 只剩记录级管理（置顶）+ ⋯ 菜单（低频/破坏性/
 *  因状态而异）——此处只上报后者所需的语境（App.vue 经 ref 调用）。 */
const emit = defineEmits<{
  "detail-change": [
    ctx: {
      name: string
      ignored: boolean
      pinned: boolean
      canTerminal: boolean
      /** 有二进制路径 → ⋯ 菜单「在 Finder 中显示」可用（2026-09-29 频率
       *  归位对调：工具域低频，自动作行收进菜单） */
      canReveal: boolean
      /** 注册表/仓库页可打开（⋯ 菜单「注册表页面」的可用性） */
      canRegistry: boolean
      canUninstall: boolean
      /** 独立工具可删（⋯ 菜单「删除工具…」的条件，引擎资格镜像） */
      canRemove: boolean
      /** 详情条目的 Agent 标记态（TitleBar ⋯ 菜单据此出 kind 三项之一）：
       *  manual = 人工标记在场（→ 恢复自动识别）；auto = 自动识别的 Agent
       *  （→ 标记为普通工具）；none = 不是 Agent（→ 标记为 Agent） */
      agentState: "none" | "auto" | "manual"
    } | null,
  ]
  /** 跨域跳转（Tools×Projects 依赖索引）：「被项目使用」行点击 → App 编排
   *  切项目域并开该项目详情（瞬时落位，不引入新形变命名）。载荷带稳定
   *  id（跳转键）+ name（展示）；旧档形态 id 缺省，App 回落按名解析 */
  "open-project": [project: UsedByProject]
  /** 列表选中数（App 状态栏「已选 n 项」镜像项目域；pane 卸载时上报 0） */
  "selection-change": [count: number]
}>()

/** 动作支持的来源（有包语义、有统一升级通道）；其余来源 UI 不出动作 */
/** 动作来源矩阵的前端镜像（真源在 engine cli/action.rs）：更新与卸载的
 *  支持面不同——npx 缓存条目开更新（npx -y pkg@latest 刷新缓存）但不出
 *  卸载（删缓存目录是 npm cache clean 的领地） */
const UPDATE_SOURCES = new Set(["homebrew", "npm", "pnpm", "bun", "cargo", "npx"])
const UNINSTALL_SOURCES = new Set(["homebrew", "npm", "pnpm", "bun", "cargo"])
const updateSupported = (tool: CliTool) => UPDATE_SOURCES.has(tool.source) && !!tool.package
const actionSupported = (tool: CliTool) => UNINSTALL_SOURCES.has(tool.source) && !!tool.package

/** 独立工具可删资格（引擎 action::removable_standalone 的前端镜像）：
 *  Standalone/Unknown 且无包语义（有包管理器可退的走卸载）。镜像只管菜单
 *  显隐，真资格在引擎——越权请求被人话报错挡回 */
const removableStandalone = (tool: CliTool) =>
  (tool.source === "standalone" || tool.source === "unknown") && !tool.package && !!tool.path

const store = useCliToolsStore()
const toasts = useToastsStore()

// ---------- 选择 ----------
const selectedKey = ref<string | null>(null)
const selected = computed<CliEntry | null>(
  () => store.tools.find((e) => e.tool.key === selectedKey.value) ?? null,
)

// ---------- 来源元数据（标签/文字色/圆点色统一走 cliSources.ts 权威表） ----------

// ---------- 状态文案与点色（状态只回答版本问题；时间态已移除） ----------
const STATUS_META: Record<CliStatus, { label: MessageKey; dot: string; labelCls: string }> = {
  update_available: { label: "cli.statusUpdate", dot: "bg-accent", labelCls: "text-accent" },
  up_to_date: {
    label: "cli.statusLatest",
    dot: "bg-status-running",
    labelCls: "text-status-running-deep",
  },
  not_checked: { label: "cli.statusUnchecked", dot: "bg-ink-muted", labelCls: "text-ink-muted" },
  ignored: { label: "cli.statusIgnored", dot: "bg-ink-muted", labelCls: "text-ink-muted" },
}

// ---------- 过滤 ----------
/** 侧栏筛选后的视图清单（不含搜索——搜索是瞬态语境，批量更新集不随它走）：
 *  updatable = 有新版本；agents = 识别为 Agent；src:<tag> = 来源/来源组 */
const scopedList = computed(() => {
  let list = store.tools
  if (props.filter === "updatable") list = list.filter((e) => e.status === "update_available")
  else if (props.filter === "agents") list = list.filter((e) => e.tool.agent_confidence != null)
  else if (props.filter.startsWith("src:")) {
    const tag = props.filter.slice(4)
    list = list.filter((e) => e.tool.source === tag || cliSourceGroupTag(e.tool.source) === tag)
  }
  return list
})

/** 展示清单 = 视图清单 ∩ 搜索命中 */
const filtered = computed(() => {
  const q = props.search.trim().toLowerCase()
  if (!q) return scopedList.value
  return scopedList.value.filter(
    (e) =>
      e.tool.name.toLowerCase().includes(q) ||
      (e.tool.package ?? "").toLowerCase().includes(q) ||
      (e.tool.bins ?? []).some((b) => b.toLowerCase().includes(q)) ||
      (e.note ?? "").toLowerCase().includes(q),
  )
})

// ---------- 列表多选与键盘导航（Finder 惯例，对齐项目画廊的区域模型） ----------
// 复用 useGallerySelection 纯状态机（行序 = 当前筛选结果）；工具域自包含裁定
// 不变——选择/游标/区域激活态都在 pane 内，不与项目画廊共享任何状态。
// 行内按钮 tabindex=-1（点击照常），键盘路径 = 方向键移动 + Enter 进详情
const {
  selectedIds: listSelectedIds,
  focusedId: listCursorId,
  isSelected,
  clearSelection,
  toggleSelect,
  rangeSelectTo,
  selectAllRows,
  selectSingle,
} = useGallerySelection(() => filtered.value.map((e) => e.tool.key))

/** 区域激活态（单一信号量，纪律与 App 画廊 galleryFocused 一致，详见
 *  AGENTS.md 焦点链已知坑）：写点仅三处事实信号——document 按压落点、
 *  focusin 落点、区域 keydown 到达；窗口级失焦由祖先类 app-window-blurred
 *  的 CSS 兜底置灰。监听器随 pane 挂载/卸载，只在工具域在场 */
const toolsFocused = ref(true)

/** 带选中按压空白：按压期间选中保持灰、松手清除（防闪强调色，画廊同款） */
const pressSuppress = ref(false)
/** 鼠标按压期间进入的容器焦点不做"首项落位"（防按下瞬间首卡闪现选中态） */
let mousePressInRegion = false

function onDocPointerdown(e: PointerEvent) {
  const el = e.target as HTMLElement | null
  const inRegion = !!el?.closest("[data-tools-region]")
  toolsFocused.value = inRegion
  if (inRegion) mousePressInRegion = true
  // 仅左键：右键菜单期间选中应保持原色
  pressSuppress.value =
    e.button === 0 && inRegion && isBlankArea(el) && listSelectedIds.value.length > 0
}

function onDocFocusin(e: FocusEvent) {
  const el = e.target
  if (el instanceof HTMLElement) toolsFocused.value = !!el.closest("[data-tools-region]")
}

function resetMousePressFlag() {
  mousePressInRegion = false
}

/** 按压被系统打断（无 click 跟随）：按压期状态全部复位 */
function cancelPressState() {
  mousePressInRegion = false
  pressSuppress.value = false
}

/** 清单区键盘（区域模型，画廊同款）：pane 根持有 tabindex，方向键/⌘A/Enter
 *  只在焦点位于本区域时生效；详情态/弹层开着时键盘语境归后者。空格无动作
 *  （启停类动词在工具域无对应物），Delete 不绑——卸载/删除按 §3.1 动作归位
 *  只从 ⋯ 菜单/右键菜单进（两步确认入口不旁路） */
function onToolsKeydown(e: KeyboardEvent) {
  if (selected.value || attrFixOpen.value || uninstallTarget.value || removeTarget.value) return
  // 键盘到达容器 = 区域持有键盘语境（WebKit 点击非聚焦骨架可能不移走焦点）
  toolsFocused.value = true
  const keys = filtered.value.map((x) => x.tool.key)
  if (keys.length === 0) return

  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a") {
    e.preventDefault()
    selectAllRows()
    return
  }
  if (e.metaKey || e.ctrlKey || e.altKey) return

  // 方向键四向：卡片网格按实际列数折行，列表视图仅上下
  if (e.key.startsWith("Arrow")) {
    e.preventDefault()
    let cols = 1
    if (props.viewForm === "card") {
      const grid = document.querySelector("[data-tools-grid]")
      cols = Math.max(
        1,
        grid ? getComputedStyle(grid).gridTemplateColumns.split(" ").filter(Boolean).length : 3,
      )
    }
    if (props.viewForm === "list" && (e.key === "ArrowLeft" || e.key === "ArrowRight")) return
    const cur = keys.indexOf(listCursorId.value ?? listSelectedIds.value.at(-1) ?? "")
    let next = cur < 0 ? 0 : cur
    if (e.key === "ArrowRight") next = Math.min(cur + 1, keys.length - 1)
    if (e.key === "ArrowLeft") next = Math.max(cur - 1, 0)
    if (e.key === "ArrowDown") next = Math.min(cur + cols, keys.length - 1)
    if (e.key === "ArrowUp") next = Math.max(cur - cols, 0)
    const key = keys[next]
    selectSingle(key)
    document.querySelector(`[data-row-id="${key}"]`)?.scrollIntoView({ block: "nearest" })
    return
  }
  if (e.key === "Enter") {
    const key = listCursorId.value
    if (key && keys.includes(key)) {
      e.preventDefault()
      void openDetail(key)
    }
  }
}

/** 区域获得焦点的落点（区域模型，画廊同款）：行内落点选中该行；鼠标按压
 *  产生的容器焦点不动选择（选中交给随后的 click 语义）；Tab 进区无选中时
 *  落到方向键游标残留位置，否则第一项 */
function onToolsFocusin(e: FocusEvent) {
  if (selected.value || attrFixOpen.value || uninstallTarget.value || removeTarget.value) return
  const row = (e.target as HTMLElement | null)?.closest("[data-row-id]")
  if (row instanceof HTMLElement) {
    const key = row.dataset.rowId
    if (key && !isSelected(key)) selectSingle(key)
    return
  }
  if (mousePressInRegion) {
    mousePressInRegion = false // 消费掉：本次容器焦点由鼠标按压带出
    return
  }
  if (listSelectedIds.value.length > 0) return
  const keys = filtered.value.map((x) => x.tool.key)
  const key = listCursorId.value && keys.includes(listCursorId.value) ? listCursorId.value : keys[0]
  if (key) selectSingle(key)
}

/** 点击语义（Finder 惯例，项目画廊同款）：Cmd/Ctrl 加减选、Shift 范围选、
 *  普通点击进详情 */
function onRowClick(entry: CliEntry, e: MouseEvent) {
  if (e.metaKey || e.ctrlKey) {
    toggleSelect(entry.tool.key)
    return
  }
  if (e.shiftKey) {
    rangeSelectTo(entry.tool.key)
    return
  }
  void openDetail(entry.tool.key)
}

/** 区域点击：行点击把焦点拉回区域（WKWebView 点击后焦点可能留在 body，
 *  方向键就到不了区域 keydown，AGENTS.md 四坑）；空白点击清多选——骨架
 *  区域（侧栏/工具栏）不经此（App 级监听同款语义：保留选中转灰） */
function onPaneClick(e: MouseEvent) {
  const el = e.target as HTMLElement | null
  if (!el) return
  // 按压收尾：解除防闪置灰（空白清除同帧生效）
  pressSuppress.value = false
  if (el.closest("[data-row-id]")) {
    const region = e.currentTarget as HTMLElement
    if (!region.contains(document.activeElement)) region.focus()
    return
  }
  if (selected.value || listSelectedIds.value.length === 0) return
  if (e.metaKey || e.ctrlKey || e.shiftKey) return
  if (el.closest("button, a, input, textarea, label, dialog, .modal-panel, .float-panel")) return
  clearSelection()
}

/** 按压目标是否为空白区（非行/按钮/输入等交互元素） */
function isBlankArea(el: HTMLElement | null): boolean {
  return !el?.closest("[data-row-id], button, a, input, textarea, label")
}

/** 版本后缀措辞按可查性分流：有更新源或配了检查命令 → "未检查"（可查
 *  而未查）；两者皆无 → "未知"（无源可查，永远查不了——自写脚本/无上游
 *  二进制，2026-09-24 用户裁定，避免"未检查"暗示可查） */
function latestSuffixKey(entry: CliEntry): MessageKey {
  return entry.checkable || entry.check_cmd ? "cli.notChecked" : "cli.latestUnknown"
}

/** 列表副行：备注与包名共存（`note · package`）；包名与命令同名时省略；
 *  缺失条目 = 人话说明整段顶替（warn 色由模板层给，副行不再说包名——
 *  那一刻用户要的是"为什么动作没了"） */
function listSubline(entry: CliEntry): string {
  if (entry.tool.cli_missing === true) return t("cli.missingNote")
  const pkg =
    entry.tool.package && entry.tool.package !== entry.tool.name ? entry.tool.package : null
  return [entry.note ?? null, pkg].filter(Boolean).join(" · ")
}

/** 包的注册表主页（none = 无统一注册表，不显示链接）。npm 系四来源
 *  （npm/pnpm/bun/npx）共用 npmjs；仓库类工具给 releases 页 */
function registryUrl(tool: CliTool, repoUrl?: string): string | null {
  const pkg = tool.package
  if (pkg) {
    switch (tool.source) {
      case "homebrew":
        return tool.cask
          ? `https://formulae.brew.sh/cask/${pkg}`
          : `https://formulae.brew.sh/formula/${pkg}`
      case "npm":
      case "pnpm":
      case "bun":
      case "npx":
        return `https://www.npmjs.com/package/${pkg}`
      case "cargo":
        return `https://crates.io/crates/${pkg}`
      case "pipx":
        return `https://pypi.org/project/${pkg}/`
      case "go":
        return `https://pkg.go.dev/${pkg}`
      default:
        break
    }
  }
  // 包语义缺席（独立/未知来源）或无注册表：配了仓库地址 → releases 页
  return repoUrl ? repoUrlToLink(repoUrl) : null
}

/** 仓库地址 → releases 页（github/cnb 拼得到路径，其余 host 回仓库主页） */
function repoUrlToLink(url: string): string {
  const r = url.replace(/\/+$/, "")
  if (/^(https?:\/\/)?(www\.)?github\.com\//i.test(r)) return `${normalizeUrl(r)}/releases`
  if (/^(https?:\/\/)?(www\.)?cnb\.cool\//i.test(r)) return `${normalizeUrl(r)}/-/releases`
  return normalizeUrl(r)
}

function normalizeUrl(input: string): string {
  return /^[a-z]+:\/\//i.test(input) ? input : `https://${input}`
}

const registryLink = computed(() => {
  const s = selected.value
  return s ? (registryUrl(s.tool, s.repo_url) ?? undefined) : undefined
})

function openRegistry() {
  const s = selected.value
  const url = s ? registryUrl(s.tool, s.repo_url) : null
  if (url) void openExternal(url)
}

/** 右栏仓库卡的 releases 链接（只按仓库算，与包语义无关——包卡与仓库卡各链各的） */
const repoLink = computed(() => {
  const r = selected.value?.repo_url
  return r ? repoUrlToLink(r) : null
})

function openRepoLink() {
  const url = repoLink.value
  if (url) void openExternal(url)
}

// ---------- 相对时间 ----------
function relDate(ms?: number): string {
  if (!ms) return ""
  const now = Date.now()
  const diffDays = Math.floor((now - ms) / 86_400_000)
  if (diffDays <= 0) return t("cli.relToday")
  if (diffDays === 1) return t("cli.relYesterday")
  if (diffDays < 30) return t("cli.relDaysAgo", { n: diffDays })
  const d = new Date(ms)
  const sameYear = d.getFullYear() === new Date().getFullYear()
  return t(sameYear ? "cli.relDate" : "cli.relDateYear", {
    y: d.getFullYear(),
    m: d.getMonth() + 1,
    d: d.getDate(),
  })
}

// ---------- 版本历史时间线（v6 .tl 形态：左色点 + 连线，行 = 版本 + 相对时间 + 标记） ----------

/** ISO 发布时间 → 毫秒（解析失败返回 undefined → 相对时间留空，不猜） */
function histTimeMs(iso: string): number | undefined {
  const v = Date.parse(iso)
  return Number.isNaN(v) ? undefined : v
}

/** 行标记：当前安装版 =「当前安装」（中性）；最高位（时间线首行）且 ≠ 当前
 *  =「最新」（accent）。首行就是当前版时只标「当前安装」——页头胶囊已说
 *  "已是最新"，不重复两个徽标 */
function histMark(point: VersionPoint, index: number): "current" | "latest" | null {
  const version = selected.value?.tool.version
  if (version && point.version === version) return "current"
  if (index === 0) return "latest"
  return null
}

/** 色点：最新 = accent、当前安装 = 运行绿、其余 = hairline-strong（v6 mockup
 *  .tl 的 dot 配方） */
function histDot(mark: "current" | "latest" | null): string {
  if (mark === "latest") return "bg-accent"
  if (mark === "current") return "bg-status-running"
  return "bg-hairline-strong"
}

// ---------- Agent 语义（反向索引、归因链接与识别事实的呈现辅助） ----------

/** 「识别方式」信息行文案（详情信息表；agent_confidence 有值才渲染——
 *  未知留尊严，不猜）。manual 只会来自人工标记（引擎快照已把 kind 合并
 *  进 agent_confidence，前端不再二次判定）；依赖嗅探已按 2026-09-29 裁定
 *  删除，只剩 manual/known 两态 */
const AGENT_CONF_LABEL: Record<AgentConfidence, MessageKey> = {
  manual: "cli.agentConfManual",
  known: "cli.agentConfKnown",
}

/** 反向索引：归因为该 Agent 安装的工具（AttributionKind=agent 且上报名与
 *  Agent 名词边界感知匹配，见 lib/agentMatch.ts——上报名是 Agent 自由
 *  填写的字符串，误配由人眼兜底）。选中工具识别为 Agent 时在详情呈现 */
const installedByAgent = computed(() => {
  const s = selected.value
  if (!s || s.tool.agent_confidence == null) return []
  return store.tools.filter(
    (e) =>
      e.tool.attribution.kind === "agent" &&
      agentNameMatches(s.tool.name, e.tool.attribution.agent ?? ""),
  )
})

/** 归因的 Agent 名 → 识别名录中该 Agent 工具的 key（同域跳转目标）。
 *  上报名与名录词边界感知匹配；名录里没有的 Agent 不出链接——跳不到的
 *  链接是死链接，宁可不链接 */
function attribAgentKey(tool: CliTool): string | null {
  if (tool.attribution.kind !== "agent") return null
  const agent = tool.attribution.agent
  if (!agent) return null
  return (
    store.tools.find((e) => e.tool.agent_confidence != null && agentNameMatches(e.tool.name, agent))
      ?.tool.key ?? null
  )
}

/** 文件大小人话化（1024 进制；B/KB/MB/GB——单位字符串双语通用不进字典） */
function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—"
  if (bytes < 1024) return `${bytes} B`
  const units = ["KB", "MB", "GB", "TB"]
  let v = bytes / 1024
  let i = 0
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024
    i++
  }
  return `${v >= 100 ? Math.round(v) : Math.round(v * 10) / 10} ${units[i]}`
}

/** 空态两态文案：机器上什么工具都没有 / 有数据但筛选或搜索无命中
 *  （诚实陈述，不留引导语） */
const emptyState = computed(() => {
  if (store.tools.length === 0) return { title: t("cli.emptyTitle"), hint: t("cli.emptyHint") }
  return { title: t("cli.noMatch", { query: props.search }), hint: "" }
})

// ---------- 归因文案（分级） ----------
function attribCard(tool: CliTool): string {
  if (tool.attribution.kind === "agent")
    return t("cli.attribAgent", { agent: tool.attribution.agent ?? "Agent" })
  if (tool.attribution.kind === "manual_ai") return t("cli.installerAi")
  if (tool.attribution.kind === "manual") return t("cli.attribMine")
  return "" // 推断/未知不上卡片
}

/** 列表「安装者」列的三值分类（2026-09-24 owner 裁定）：手动安装 / AI /
 *  不确定——列是分类位不是叙事位，推断与未知同归"不确定"，每行必有值。
 *  完整归因（谁上报/何时/证据）仍在详情页 */
function installerLabel(tool: CliTool): MessageKey {
  switch (tool.attribution.kind) {
    case "manual":
      return "cli.installerManual"
    case "agent":
    case "manual_ai":
      return "cli.installerAi"
    default:
      return "cli.installerUnknown"
  }
}

function attribDetail(tool: CliTool): string {
  const when = tool.attribution.at_ms ? relDate(tool.attribution.at_ms) : ""
  switch (tool.attribution.kind) {
    case "agent":
      return when
        ? `${t("cli.attribDetailAgent", { agent: tool.attribution.agent ?? "Agent" })} · ${when}`
        : t("cli.attribDetailAgent", { agent: tool.attribution.agent ?? "Agent" })
    case "manual_ai":
      return t("cli.attribDetailManualAi")
    case "manual":
      return t("cli.attribDetailMine")
    case "inferred":
      return t("cli.attribDetailInferred")
    default:
      return t("cli.attribUnknown")
  }
}

// ---------- 动作 ----------
/** 全部检查（TitleBar ⟳ 语境；spinner 归 TitleBar 的 store.checking） */
async function checkAll() {
  try {
    await store.checkUpdates()
  } catch {
    toasts.push(t("cli.checkFailed"), "error")
  }
}

const checkingKey = ref<string | null>(null)
let checkingKeyTimer: ReturnType<typeof setTimeout> | undefined
/** 当前单工具检查是否来自绑定校验（verifyRepoBinding）：校验路径的失败
 *  降级静默（P2-3）——校验是探索性的，"查不到"是合法结果不是异常，仓库格
 *  副文案是唯一反馈；手动检查（checkOne）的失败 toast 保持不变 */
let checkingFromVerify = false

/** 15s 兜底熄火（网络慢于兜底窗口时别让按钮一直转；单请求注册表超时 5s）。
 *  超时 toast 只给手动检查：手动点了没反应，toast 是唯一可见通道；校验
 *  路径的超时与副文案（repoNoResult）形成双信号会打架，吞掉（P2-3） */
function armCheckingFallback() {
  clearTimeout(checkingKeyTimer)
  const fromVerify = checkingFromVerify
  checkingKeyTimer = setTimeout(() => {
    if (checkingKey.value) {
      checkingKey.value = null
      if (!fromVerify) toasts.push(t("cli.checkFailed"), "error")
    }
  }, 15_000)
}

/** 单工具检查（卡片/详情入口）：只查它，不惊动其余工具。
 *  有更新源 → 查注册表（异步：结果经 cli-event 回流，由下方 watch 熄灭
 *  spinner，15s 兜底）；无更新源但配置了自定义检查命令 → 同步跑完即出
 *  结果 toast，必须当场熄灭——引擎只在输出能解析出版本号时才广播事件
 *  （engine.rs run_cli_user_command），解析不了/命令失败都不回流，
 *  靠 watch 等会把按钮白转 15 秒（2026-09-27 评审修复） */
async function checkOne(entry: CliEntry) {
  if (checkingKey.value) return
  // 无通道的哑路径先出局（状态徽章位的就近 spinner 由下方 busyLabel 驱动）
  if (!entry.checkable && !entry.check_cmd) return
  checkingKey.value = entry.tool.key
  checkingFromVerify = false
  try {
    if (entry.checkable) {
      await store.checkUpdates(entry.tool.key)
    } else {
      const result = await store.runUserCommand(entry.tool.key, "check")
      toasts.push(t("cli.checkResult", { result }))
      checkingKey.value = null
    }
  } catch {
    // 失败已 toast，不能让 spinner 挂到兜底超时
    checkingKey.value = null
    toasts.push(t("cli.checkFailed"), "error")
    return
  }
  armCheckingFallback()
}

/** 动作进行中的就近提示：状态徽章位（名称旁）转 spinner，完成后自然回到
 *  有新版本/已是最新——徽章位本身就是进度与结果的载体，无需 toast。
 *  更新与检查同时进行时显示更新（长动作优先）；删除只在详情态发起，徽章位
 *  反馈是删除中卡片消失前的过渡 */
function busyLabel(key: string): MessageKey | null {
  if (store.runningActions[key] === "update") return "cli.updating"
  if (store.runningActions[key] === "remove") return "cli.removing"
  // 批量更新在途（含排队）：v1 不区分排队/执行，行按钮统一转圈（迭代规划 §二）
  if (isBatchBusy(key)) return "cli.updating"
  if (checkingKey.value === key) return "cli.checking"
  return null
}

// 检查完成即清 spinner 并提示结果：结果经 cli-event 回流后 store.tools 重算。
// "真的落地"不能只看条目引用变化——任何无关事件都会触发全量重拉、所有条目
// 引用齐变（无关动作会提前熄 spinner、提示错误结果）；检查动作必然刷新
// checked_at 或 latest，以此为落地判据
watch(
  () => (checkingKey.value ? store.tools.find((e) => e.tool.key === checkingKey.value) : null),
  (entry, prev) => {
    if (!checkingKey.value || !prev || !entry) return
    const landed =
      entry.tool.checked_at_ms !== prev.tool.checked_at_ms || entry.tool.latest !== prev.tool.latest
    if (!landed) return
    clearTimeout(checkingKeyTimer)
    checkingKey.value = null
    // 结果不另 toast：状态徽章位从 spinner 回到 有新版本/已是最新，就近即结果
  },
)

async function rescan() {
  await store.rescan()
}

// ---------- 复制（TitleBar ⋯ 菜单入口；成功静默——与项目域标题栏复制同语言） ----------
async function copyPath(tool: CliTool) {
  try {
    await writeText(tool.path)
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

async function setUser(patch: Parameters<typeof store.setUser>[1]) {
  if (!selectedKey.value) return
  try {
    await store.setUser(selectedKey.value, patch)
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

/** 右键菜单的写入口：作用于被右键的条目（列表态没有 selectedKey——setUser
 *  的详情态守卫会吞掉动作，菜单动作必须自带目标键） */
async function setUserFor(key: string, patch: CliUserPatch) {
  try {
    await store.setUser(key, patch)
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

// ---------- 详情动作（页头动作行，v6 动作归位；形变切换路径上的元素——落位瞬时） ----------

/** 动作行条件（2026-09-29 v6 迁移定稿；同日 Finder 频率归位对调）：更新仅有
 *  新版本（或自配升级命令）时出、检查仅可查（注册表源或自定义检查命令）
 *  时出；Finder 收 ⋯ 菜单（canReveal 上报 TitleBar），不在动作行。
 *  缺失条目（cli_missing）无本体可动——更新/检查一律不出（0.9.1 ④） */
const detailCanUpdate = computed(() => {
  const s = selected.value
  return (
    !!s &&
    s.tool.cli_missing !== true &&
    (s.update_cmd !== undefined || (s.status === "update_available" && updateSupported(s.tool)))
  )
})
const detailUpdating = computed(() => {
  const s = selected.value
  return !!s && (store.runningActions[s.tool.key] === "update" || isBatchBusy(s.tool.key))
})
const detailCanCheck = computed(() => {
  const s = selected.value
  return !!s && s.tool.cli_missing !== true && Boolean(s.checkable || s.check_cmd)
})
const detailChecking = computed(() => {
  const s = selected.value
  return !!s && checkingKey.value === s.tool.key
})

function checkOneSelected() {
  const s = selected.value
  if (s) void checkOne(s)
}

function toggleIgnoreSelected() {
  const s = selected.value
  if (s) void setUser({ ignored: s.status !== "ignored" })
}

function togglePinSelected() {
  const s = selected.value
  if (s) void setUser({ pinned: !s.pinned })
}

// ---------- Agent 标记（详情态 ⋯ 菜单与清单右键同一写入口 cli-user kind） ----------
// 详情态此前只有清单右键能标记（2026-09-28 评审 P1-2）：TitleBar ⋯ 菜单按
// 当前条目的 agent 状态条件出一项——不是 Agent → 标记为 Agent；自动识别
// 的 Agent → 标记为普通工具；人工标记 → 恢复自动识别

function markAgentSelected() {
  void setUser({ kind: "agent" })
}

function markToolSelected() {
  void setUser({ kind: "tool" })
}

function clearKindSelected() {
  void setUser({ clear_kind: true })
}

function revealSelected() {
  const s = selected.value
  if (s?.tool.path) revealInFinder(s.tool.path)
}

/** ⋯ 菜单「注册表页面」（2026-09-29 v6 收敛）：registry 链接的菜单入口——
 *  信息表包名/仓库值旁的 ↗ 仍是就近入口，两者并存不互斥 */
function openSelectedRegistry() {
  const s = selected.value
  const url = s ? registryUrl(s.tool, s.repo_url) : null
  if (url) void openExternal(url)
}

/** 更新（二期）：直接执行——按钮即逐项确认；进度经事件回流，成功不 toast（重扫即结果） */
function updateEntry(entry: CliEntry) {
  // 就近反馈：进行中动作行按钮转 spinner（detailUpdating/detailChecking），
  // 完成/失败回到终态（引擎在返回前已完成版本回填与重扫）；失败 toast 是唯一错误通道
  const run =
    entry.update_cmd !== undefined
      ? store.runUserCommand(entry.tool.key, "update")
      : store.runAction(entry.tool.key, "update")
  run.catch((e: unknown) => toasts.push(tError(e), "error"))
}

function updateSelected() {
  const s = selected.value
  if (s) updateEntry(s)
}

/** 在终端中打开（目录语义）：项目 → 工作目录；工具 → 二进制所在目录 */
async function openTerminalFor(entry: CliEntry) {
  const path = entry.tool.path
  if (!path) return
  const dir = path.replace(/\/[^/]+$/, "")
  try {
    await api.terminalOpen(dir)
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

function openSelectedTerminal() {
  const s = selected.value
  if (s) void openTerminalFor(s)
}

/** 工具右键菜单（卡片/列表行同构）：与项目域右键同一语法——状态动作置顶、
 *  查看/打开居中、危险动作沉底。动作全部复用既有通道（检查/更新/置顶/忽略/
 *  卸载两步确认的入口），不新增 IPC 面；pending 存根无路径的项禁用不隐藏
 *  （禁用比消失诚实——看得见"有这能力但此刻不可用"） */
async function onToolContext(entry: CliEntry) {
  const key = entry.tool.key
  // 右键未选中的行：选择重置为该行（Finder 惯例）。多选态下菜单仍作用于
  // 被右键的条目——批量动作未开，菜单内容不随多选切换
  if (!isSelected(key)) selectSingle(key)
  // 缺失条目（0.9.1 ④）：没有本体，检查/更新/卸载都没有意义——整组不出
  //（菜单还在的项：查看/打开/复制/置顶/忽略/标记）
  const missing = entry.tool.cli_missing === true
  const canUpdate =
    !missing &&
    (entry.update_cmd !== undefined ||
      (entry.status === "update_available" && updateSupported(entry.tool)))
  const hasPath = Boolean(entry.tool.path)
  const items: NativeMenuEntry[] = []
  if (!missing && (entry.checkable || entry.check_cmd)) {
    items.push({
      type: "item",
      id: "check",
      label: t("cli.checkUpdates"),
      disabled: checkingKey.value === key,
    })
  }
  if (canUpdate) {
    items.push({
      type: "item",
      id: "update",
      label: t("cli.updateTo", { version: entry.tool.latest ?? "" }),
      disabled: store.runningActions[key] === "update",
    })
  }
  if (items.length > 0) items.push({ type: "separator" })
  items.push(
    { type: "item", id: "terminal", label: t("common.openInTerminal"), disabled: !hasPath },
    { type: "item", id: "reveal", label: t("cli.revealInFinder"), disabled: !hasPath },
    { type: "item", id: "copyPath", label: t("cli.copyPath"), disabled: !hasPath },
  )
  if (entry.tool.install_cmd) {
    items.push({ type: "item", id: "copyInstall", label: t("cli.copyInstallCmd") })
  }
  items.push(
    { type: "separator" },
    {
      type: "item",
      id: "pin",
      label: entry.pinned ? t("cli.unpin") : t("cli.pin"),
    },
    {
      type: "item",
      id: "ignore",
      label: entry.status === "ignored" ? t("cli.unignoreUpdates") : t("cli.ignoreUpdates"),
    },
    // Agent 识别的人工兜底（cli-user.json kind；终局覆盖扫描识别）：
    // 未标记时给两个方向，已标记时只给"恢复自动识别"
    { type: "separator" },
  )
  if (entry.kind === undefined) {
    items.push(
      { type: "item", id: "markAgent", label: t("cli.markAsAgent") },
      { type: "item", id: "markTool", label: t("cli.markAsTool") },
    )
  } else {
    items.push({ type: "item", id: "clearKind", label: t("cli.clearAgentMark") })
  }
  if (actionSupported(entry.tool) && !missing) {
    items.push({ type: "separator" }, { type: "item", id: "uninstall", label: t("cli.uninstall") })
  }
  await popupNativeMenu(items, (id) => void onToolCtxAction(id, entry))
}

async function onToolCtxAction(id: string, entry: CliEntry) {
  switch (id) {
    case "check":
      await checkOne(entry)
      break
    case "update":
      updateEntry(entry)
      break
    case "terminal":
      await openTerminalFor(entry)
      break
    case "reveal":
      if (entry.tool.path) revealInFinder(entry.tool.path)
      break
    case "copyPath":
      await copyPath(entry.tool)
      break
    case "copyInstall":
      try {
        await writeText(entry.tool.install_cmd ?? "")
      } catch (e) {
        toasts.push(tError(e), "error")
      }
      break
    case "pin":
      await setUserFor(entry.tool.key, { pinned: !entry.pinned })
      break
    case "ignore":
      await setUserFor(entry.tool.key, { ignored: entry.status !== "ignored" })
      break
    case "markAgent":
      await setUserFor(entry.tool.key, { kind: "agent" })
      break
    case "markTool":
      await setUserFor(entry.tool.key, { kind: "tool" })
      break
    case "clearKind":
      await setUserFor(entry.tool.key, { clear_kind: true })
      break
    case "uninstall":
      uninstallTarget.value = entry
      break
  }
}

/** 卸载两步确认：⋯ 菜单（第一步意图）→ 本确认框（第二步）；对齐删除确认交互 */
const uninstallTarget = ref<CliEntry | null>(null)

function confirmUninstallSelected() {
  const s = selected.value
  if (s && actionSupported(s.tool)) uninstallTarget.value = s
}

function doUninstall() {
  const target = uninstallTarget.value
  uninstallTarget.value = null
  if (!target) return
  store
    .runAction(target.tool.key, "uninstall")
    .catch((e: unknown) => toasts.push(tError(e), "error"))
}

/** 独立工具删除两步确认（P1 循环 C，§3.1 破坏性动作单入口）：⋯ 菜单
 *  （第一步意图，TitleBar）→ 本确认框（第二步，danger 形制、文案点明废纸篓
 *  可撤销）。执行走 cli_run_action(remove)；进度经事件回流，条目随引擎
 *  收尾即时消失（行消失即结果，成功不 toast）；失败长驻动作输出卡 + toast */
const removeTarget = ref<CliEntry | null>(null)

function confirmRemoveSelected() {
  const s = selected.value
  if (s && removableStandalone(s.tool)) removeTarget.value = s
}

function doRemove() {
  const target = removeTarget.value
  removeTarget.value = null
  if (!target) return
  store.runAction(target.tool.key, "remove").catch((e: unknown) => toasts.push(tError(e), "error"))
}

// ---------- 全部更新（0.9.1 ②）：待命 → 风险确认 → 串行运行 → 结果常驻 ----------
// 条挂清单顶部，作用域随 2026-10-13 二次裁定收窄：只在侧栏「可更新」（updatable）
// 与「Agents」（agents）两个视图出场——all / src:<tag> 视图不出条；批量集 =
// 当前视图清单内的可更新条目（从 scopedList 派生，顺序同清单）。≥2 阈值按视图内
// 计数（单个就地 ↓ 即可，不打扰）；搜索态照旧收起（搜索是瞬态语境）；切走视图
// 只隐藏不丢状态，切回来运行/结果态还在。行为权威：0.9.1 迭代规划 §三 §四。
// 反馈语言（UI-RULES §4）：成功零 toast、结果行接棒；失败聚合进结果行不 toast
//（失败者行内 ↓ 即重试入口）。确认后逐个串行调用既有单工具更新动作（前端不
// 并发；引擎同源队列是第二道兜底），运行期间批内行内按钮同步 busy。

const updateAllPhase = ref<"idle" | "running" | "done">("idle")
/** 批内队列：确认时刻的可更新集快照（运行中清单刷新不改写队列） */
const updateAllQueue = ref<UpdateAllItem[]>([])
/** 当前推进到的批内下标（0 起始；运行文案里 +1） */
const updateAllIndex = ref(0)
const updateAllResults = ref<UpdateAllOutcome[]>([])
const updateAllConfirmOpen = ref(false)

/** 条的出场视图（2026-10-13 裁定）：仅 updatable / agents 两个侧栏视图 */
const updateBarScoped = computed(() => props.filter === "updatable" || props.filter === "agents")

/** 批量集 = 当前视图清单内的可更新条目（视图外恒空——all / src 视图不出条
 *  也不给批量语义；此处传视图清单而非全量清单，资格判定仍在 updateAllBatch） */
const updateAllBatchList = computed(() =>
  updateBarScoped.value ? updateAllBatch(scopedList.value) : [],
)

/** 批内条目（含排队中）的行内 busy（v1 不区分排队/执行——行按钮统一转圈，
 *  与引擎 active_actions 语义一致） */
function isBatchBusy(key: string): boolean {
  return updateAllPhase.value === "running" && updateAllQueue.value.some((i) => i.key === key)
}

/** 条可见性：在出场视图内且非搜索语境，且（待命且视图内可更新集 ≥2 / 运行中 /
 *  结果态常驻；结果行的让位重置见下方 watch）。切走视图 = 整条隐藏，状态保留 */
const updateBarVisible = computed(() => {
  if (!updateBarScoped.value || props.search.trim() !== "") return false
  if (updateAllPhase.value === "idle") return updateAllBatchList.value.length >= 2
  return true
})

/** 呈现模型（语义在 pane 算好，UpdateAllBar 只管长相与文案组装） */
const updateBarModel = computed<UpdateAllBarModel | null>(() => {
  const phase = updateAllPhase.value
  if (phase === "running") {
    return {
      phase: "running",
      current: updateAllQueue.value[updateAllIndex.value]?.name ?? "",
      index: updateAllIndex.value + 1,
      total: updateAllQueue.value.length,
    }
  }
  if (phase === "done") {
    const ok = updateAllResults.value.filter((r) => r.ok)
    const failed = updateAllResults.value.filter((r) => !r.ok)
    if (failed.length === 0) {
      return {
        phase: "success",
        pairs: ok.map((r) => ({
          key: r.key,
          name: r.name,
          // from→to 从动作前后 store 里的版本取；to 未变（自升级命令等无
          // 版本号变化的形态）只报名不硬凑箭头
          ver:
            r.to == null || r.to === r.from
              ? undefined
              : r.from
                ? `${r.from} → ${r.to}`
                : `→ ${r.to}`,
        })),
      }
    }
    const joiner = locale.value === "en" ? ", " : "、"
    return {
      phase: "partial",
      okCount: ok.length,
      failText: t("cli.updateAllFailCount", {
        m: failed.length,
        names: failed
          .map((f) =>
            t("cli.updateAllFailItem", {
              name: f.name,
              reason: f.reason ?? t("cli.updateAllFailGeneric"),
            }),
          )
          .join(joiner),
      }),
    }
  }
  const batch = updateAllBatchList.value
  if (batch.length < 2) return null
  return {
    phase: "standby",
    count: batch.length,
    names: batch.map((e) => e.tool.name).join(", "),
  }
})

function resetUpdateAllBar() {
  updateAllPhase.value = "idle"
  updateAllQueue.value = []
  updateAllIndex.value = 0
  updateAllResults.value = []
}

/** 结果行的让位：下一次清单刷新出现「上一批没处理过」的新可更新集（≥2）时
 *  重置回待命。让位只在其所属视图语境生效——批量集随视图走（视图外恒空，
 *  watch 被 length<2 守卫挡住），切走视图只隐藏不丢状态，切回来还在。
 *  批内遗留（失败者 / 无版本号变化的自升级成功）不触发——那是
 *  结果行自己刚说过的事，原地再弹一遍待命条等于把同一句话连说两次 */
watch(updateAllBatchList, (batch) => {
  if (updateAllPhase.value !== "done" || batch.length < 2) return
  const processed = new Set(updateAllQueue.value.map((i) => i.key))
  if (batch.some((e) => !processed.has(e.tool.key))) resetUpdateAllBar()
})

function requestUpdateAll() {
  if (updateAllBatchList.value.length < 2) return
  updateAllConfirmOpen.value = true
}

/** 确认后的串行推进：runOne 与行内更新同一动作通道（自配升级命令走
 *  run_user_command，其余走包管理器动作）；引擎在动作返回前已回填版本
 *  （重扫随后），刷新本地镜像读 from→to 的 to。失败不 toast——聚进结果行 */
function confirmUpdateAll() {
  updateAllConfirmOpen.value = false
  const items = updateAllBatchList.value.map(toUpdateAllItem)
  if (items.length === 0) return
  updateAllQueue.value = items
  updateAllIndex.value = 0
  updateAllResults.value = []
  updateAllPhase.value = "running"
  void runUpdateAll(items)
}

async function runUpdateAll(items: UpdateAllItem[]) {
  const outcomes = await runUpdateAllSerial(
    items,
    async (key) => {
      const entry = store.tools.find((e) => e.tool.key === key)
      if (entry?.update_cmd !== undefined) await store.runUserCommand(key, "update")
      else await store.runAction(key, "update")
      await store.refresh().catch(() => {})
    },
    (key) => store.tools.find((e) => e.tool.key === key)?.tool.version,
    (i) => {
      updateAllIndex.value = i
    },
  )
  updateAllResults.value = outcomes
  updateAllPhase.value = "done"
  // 完成后再对账一次清单（每个动作引擎已各自触发重扫，这里只取最终快照；
  // 下一轮新可更新集出现时由上方 watch 让位重置）
  await store.refresh().catch(() => {})
}

const updateAllConfirmLines = computed(() => [
  t("cli.updateAllConfirmBody1"),
  t("cli.updateAllConfirmBody2"),
  t("cli.updateAllConfirmBody3"),
])

// ---------- 右栏「常用指令」行 ----------
// 注册表工具由来源矩阵生成（展示镜像——执行的真源在 engine action.rs）；
// 独立工具显示人工层配置的自定义命令；仓库类工具给"重装即升级"的复制行
//（curl|sh 不由 GUI 代跑——远程脚本管道执行是安全红线，复制给用户去终端）
function actionCommands(
  tool: CliTool,
  pkg: string,
): { install?: string; upgrade: string; uninstall?: string } | null {
  switch (tool.source) {
    case "homebrew":
      // cask 与 formula 同为 Homebrew，命令必须分流（--cask 缺失会按
      // formula 名误查/误卸）；镜像 engine action.rs 的 cask 分支
      if (tool.cask) {
        return {
          install: `brew install --cask ${pkg}`,
          upgrade: `brew upgrade --cask ${pkg}`,
          uninstall: `brew uninstall --cask ${pkg}`,
        }
      }
      return {
        install: `brew install ${pkg}`,
        upgrade: `brew upgrade ${pkg}`,
        uninstall: `brew uninstall ${pkg}`,
      }
    case "npm":
      return {
        install: `npm install -g ${pkg}@latest`,
        upgrade: `npm install -g ${pkg}@latest`,
        uninstall: `npm uninstall -g ${pkg}`,
      }
    case "pnpm":
      return {
        install: `pnpm add -g ${pkg}`,
        upgrade: `pnpm add -g ${pkg}@latest`,
        uninstall: `pnpm remove -g ${pkg}`,
      }
    case "bun":
      return {
        install: `bun add -g ${pkg}`,
        upgrade: `bun add -g ${pkg}@latest`,
        uninstall: `bun remove -g ${pkg}`,
      }
    case "cargo":
      return {
        install: `cargo install ${pkg}`,
        upgrade: `cargo install ${pkg}`,
        uninstall: `cargo uninstall ${pkg}`,
      }
    case "npx":
      // 展示形态不带引擎执行时的 --version 尾参（那是非交互快退的实现
      // 细节）——用户在终端敲这条同样能刷新缓存
      return { upgrade: `npx -y ${pkg}@latest` }
    default:
      return null
  }
}

/** 常用指令行点击：框选整行命令并写入剪贴板（2026-10-05 detail-fix 裁定：
 *  选区即反馈，不出现复制图标、不弹 toast——复制成功静默纪律；剪贴板写入
 *  失败极罕见，选区已是可见动作，不为此引入反馈面） */
async function selectAndCopyRow(e: MouseEvent | KeyboardEvent, cmd: string) {
  const el = e.currentTarget as HTMLElement
  const sel = window.getSelection()
  if (sel) {
    const range = document.createRange()
    range.selectNodeContents(el)
    sel.removeAllRanges()
    sel.addRange(range)
  }
  try {
    await writeText(cmd)
  } catch {
    /* 失败静默（选区已是可见动作，不另设反馈面） */
  }
}

const railCommands = computed(() => {
  const sel = selected.value
  if (!sel) return []
  const rows: { label: string; cmd: string }[] = []
  const pkg = sel.tool.package
  // 门按更新源走（npx 有升级行无卸载行）；缺的行不渲染——npx 没有"安装"
  // 语义（缓存态，无常驻安装），卸载是 npm cache clean 的领地
  if (pkg && updateSupported(sel.tool)) {
    const c = actionCommands(sel.tool, pkg)
    if (c) {
      if (c.install) rows.push({ label: t("cli.cmdInstall"), cmd: c.install })
      rows.push({ label: t("cli.cmdUpgrade"), cmd: c.upgrade })
      if (c.uninstall) rows.push({ label: t("cli.cmdUninstall"), cmd: c.uninstall })
    }
  }
  // 仓库类工具：安装命令原文（curl … | sh）即升级通道——只复制不执行
  if (sel.repo_url && sel.tool.install_cmd) {
    rows.push({ label: t("cli.cmdReinstall"), cmd: sel.tool.install_cmd })
  }
  if (sel.check_cmd) rows.push({ label: t("cli.cmdCheck"), cmd: sel.check_cmd })
  if (sel.update_cmd) rows.push({ label: t("cli.cmdSelfUpdate"), cmd: sel.update_cmd })
  return rows
})

// ---------- 自定义命令配置（无更新源工具；即点即编同备注） ----------
const cmdEditing = ref<null | "check" | "update" | "repo">(null)
const cmdDraft = ref("")
const cmdInputRef = ref<HTMLInputElement | null>(null)

function startCmdEdit(field: "check" | "update" | "repo") {
  const sel = selected.value
  if (!sel) return
  cmdDraft.value =
    field === "check"
      ? (sel.check_cmd ?? "")
      : field === "update"
        ? (sel.update_cmd ?? "")
        : (sel.repo_url ?? "")
  cmdEditing.value = field
  // 渲染后立即聚焦：按钮卸载会把焦点跌回 body，不聚焦的话开头几个
  // 字符会被吞（真机踩过：tapd-cli 存成了 apd-cli）
  void nextTick(() => cmdInputRef.value?.focus())
}

async function saveCmdEdit() {
  const field = cmdEditing.value
  const sel = selected.value
  cmdEditing.value = null
  if (!field || !sel) return
  const value = cmdDraft.value.trim()
  if (field === "repo" && value && !looksLikeRepoUrl(value)) {
    toasts.push(t("cli.repoInvalid"), "error")
    return
  }
  const patch =
    field === "check"
      ? { check_cmd: value }
      : field === "update"
        ? { update_cmd: value }
        : { repo_url: value }
  await setUser(patch)
  // 更新来源校验闭环（P1 循环 C）：绑定落地即自动验证一次——用户意图明确，
  // 复用单工具检查通道（GUI 路径 force=true 不受 TTL）。结果驱动既有状态机
  // （查到 = 版本对得上/有新版本；查不到 = 留在「未检查」，仓库格副文案
  // 诚实解释）。清除绑定（空串）不触发
  if (field === "repo" && value) void verifyRepoBinding(sel.tool.key)
}

/** 绑定后的单工具验证：与 checkOne 同一 spinner/兜底机制（徽章位转检测中、
 *  15s 超时熄火），但不走 entry.checkable 的前置闸门——保存回调里的条目
 *  还是旧快照（事件未回流），可查性以引擎侧最新判定为准。
 *  失败降级静默（P2-3）：校验是探索性的，"查不到/查失败"是合法结果不是
 *  异常——仓库格副文案（repoNoResult/未检查态）是唯一反馈，error toast
 *  与它并出就是双重信号打架；手动检查的失败 toast 不变（checkOne）。
 *  并发排队（P2-2）：绑定时恰有检查在跑不能直接 return 吞掉（绑定保存了
 *  却没验证是静默漏洞），记下待验证键、当前检查结束（下方 watch 见
 *  checkingKey 归零）后补发一次——单工具检查 force 幂等，重发无副作用 */
let pendingVerifyKey: string | null = null
async function verifyRepoBinding(key: string) {
  if (checkingKey.value) {
    pendingVerifyKey = key
    return
  }
  checkingKey.value = key
  checkingFromVerify = true
  try {
    await store.checkUpdates(key)
  } catch {
    // 校验失败静默（P2-3）：副文案是唯一反馈；但 spinner 不能挂着
    checkingKey.value = null
    return
  }
  armCheckingFallback()
}

// P2-2 补发：当前检查结束（checkingKey 归零——结果落地 watch / 失败
// catch / 15s 兜底都汇到这条）时补发排队的绑定验证。组件卸载后 watch 随
// setup 作用域销毁，不会在域外重发
watch(checkingKey, (now, prev) => {
  if (prev && !now && pendingVerifyKey) {
    const key = pendingVerifyKey
    pendingVerifyKey = null
    void verifyRepoBinding(key)
  }
})

/** 仓库地址形状（引擎 parse_repo_url 的前端镜像校验，拦住明显误输；
 *  最终权威在引擎——解析不出只是不生效，不会存坏数据） */
function looksLikeRepoUrl(value: string): boolean {
  return /^(https?:\/\/|git@)?[\w.-]+\.[a-z]{2,}(:|\/)[\w./-]+$/i.test(value)
}

// ---------- 详情语境上报（TitleBar 详情态 + App 侧栏全屏覆盖依据） ----------

/** Agent 标记态：人工 kind 在场 → manual；否则按自动识别有无 → auto / none
 *  （TitleBar ⋯ 菜单据此条件出「标记为 Agent / 标记为普通工具 / 恢复自动
 *  识别」三项之一，与清单右键同一写入口） */
function agentStateOf(s: CliEntry): "none" | "auto" | "manual" {
  if (s.kind !== undefined) return "manual"
  return s.tool.agent_confidence != null ? "auto" : "none"
}

const detailCtx = computed(() => {
  const s = selected.value
  if (!s) return null
  // 缺失条目（cli_missing）：没有本体 → 卸载/删除不再是合法动作（0.9.1 ④）；
  // 终端/Finder 随路径缺席自然不可用
  const missing = s.tool.cli_missing === true
  return {
    name: s.tool.name,
    ignored: s.status === "ignored",
    pinned: s.pinned,
    canTerminal: Boolean(s.tool.path),
    canReveal: Boolean(s.tool.path),
    canRegistry: registryUrl(s.tool, s.repo_url) != null,
    canUninstall: !missing && actionSupported(s.tool),
    canRemove: !missing && removableStandalone(s.tool),
    // Agent 标记态（与右键菜单的 kind 三项同一判定，写点单份）：
    // 人工 kind 在场 → manual；否则按自动识别有无 → auto / none
    agentState: agentStateOf(s),
  }
})
watch(detailCtx, (v) => emit("detail-change", v))
// 列表选中数上报（App 状态栏）；卸载（域切走）时归零
watch(listSelectedIds, (v) => emit("selection-change", v.length))
// 组件卸载（域切走）时语境残留会让 TitleBar 卡在详情态；兜底定时器一并清
onUnmounted(() => {
  emit("detail-change", null)
  emit("selection-change", 0)
  clearTimeout(checkingKeyTimer)
})

// ---------- 备注（点击值区直接进入编辑，失焦/回车自动保存，Esc 放弃） ----------
const noteEditing = ref(false)
const noteDraft = ref("")
const noteInputRef = ref<HTMLInputElement | null>(null)

function startNoteEdit(entry: CliEntry) {
  noteDraft.value = entry.note ?? ""
  noteEditing.value = true
  void nextTick(() => noteInputRef.value?.focus())
}

async function saveNote() {
  if (!noteEditing.value) return
  noteEditing.value = false
  // 清除语义 = 空串（IPC 上 null 会反序列化为"不改动"——serde 陷阱）
  await setUser({ note: noteDraft.value.trim() })
}

function cancelNoteEdit() {
  // 先摘 editing 再失焦：卸载中的 input 不派发 blur，saveNote 的 guard 双保险
  noteEditing.value = false
}

// ---------- 归因修正 sheet（表单与焦点管理在 CliAttrFixSheet，此处只留开关与保存语义） ----------
const attrFixOpen = ref(false)

function openAttrFix() {
  attrFixOpen.value = true
}

/** 详情归因行的 ↗ 链接：跳归因 Agent 的工具详情（同域；目标见 attribAgentKey） */
function openAttribAgent() {
  const key = selected.value ? attribAgentKey(selected.value.tool) : null
  if (key) void openToolDetail(key)
}

async function onAttrFixSave(choice: "mine" | "ai" | "unknown", agent: string) {
  attrFixOpen.value = false
  // 「不确定」= 清除人工归因：走显式 clear_attribution（null 会变成"不改动"）
  if (choice === "unknown") {
    await setUser({ clear_attribution: true })
  } else if (choice === "mine") {
    await setUser({ attribution: "mine" })
  } else {
    await setUser({ attribution: { ai: { agent: agent.trim() || undefined } } })
  }
}

// ---------- 动作输出卡（更新/卸载/自定义命令的实时尾巴；冷开回填引擎留档） ----------
const actionLog = computed(() =>
  selectedKey.value ? store.actionLogs[selectedKey.value] : undefined,
)
/** 卡片可见性不对称：执行中或上次失败才露面——成功卡随 end 收起，结果由
 *  徽章位就近呈现（顶部这个位子只给"正在发生/需要处理"的事） */
const visibleActionLog = computed(() => {
  const log = actionLog.value
  return log && (log.running || log.ok === false) ? log : undefined
})
/** 动作种类 → 徽章/菜单同款文案键 */
const ACTION_KIND_LABEL: Record<string, MessageKey> = {
  check: "cli.checkUpdates",
  update: "cli.update",
  uninstall: "cli.uninstall",
  remove: "cli.removeAction",
}
const actionLogBox = ref<HTMLElement | null>(null)
// 执行中尾巴自动贴底（用户手动上滚浏览历史时不打扰——只在 running 时贴）
watch(
  () => {
    const log = actionLog.value
    return log?.running ? log.text.length : -1
  },
  () =>
    void nextTick(() => {
      const el = actionLogBox.value
      if (el) el.scrollTop = el.scrollHeight
    }),
)

// ---------- 帮助手册（右栏折叠卡，v6 自 TitleBar 📖 迁入；实时跑 help 三通道拉全文） ----------
// owner 2026-09-27 裁定：默认不展示子命令，点击卡片才实时执行 help 并呈现
// CLI 原始输出的全部内容——不解析不缓存，原文即真相（再点收起，重开重拉）
const helpManual = ref<{ key: string; loading: boolean; text: string; failed: boolean } | null>(
  null,
)

async function toggleHelpManual() {
  const s = selected.value
  if (!s) return
  if (helpManual.value?.key === s.tool.key) {
    helpManual.value = null
    return
  }
  helpManual.value = { key: s.tool.key, loading: true, text: "", failed: false }
  try {
    const text = await api.cliFetchHelp(s.tool.key)
    helpManual.value = { key: s.tool.key, loading: false, text, failed: false }
  } catch {
    // 面板内呈现失败态（手册是显式动作，静默等于没反应）；下次点击重试
    helpManual.value = { key: s.tool.key, loading: false, text: "", failed: true }
  }
}

watch(selectedKey, (key) => {
  if (!key) return
  // 动作输出卡冷开补齐（本地无尾巴时拉引擎留档；有尾巴说明事件已在流）
  void store.backfillActionLog(key)
})

// ---------- 详情开合（View Transitions：锚点先落 DOM 再启动形变，见 vt.ts 契约） ----------
const transitioningKey = ref<string | null>(null)

async function openDetail(key: string) {
  if (selectedKey.value) return
  noteEditing.value = false
  // 进入详情即离开列表语境：清空多选；游标留在本次打开的行上——
  // 返回清单后 Tab 回区，落位指向用户看过的行（画廊同款）
  clearSelection()
  listCursorId.value = key
  transitioningKey.value = key
  await nextTick()
  await withViewTransition(() => {
    selectedKey.value = key
  })
  transitioningKey.value = null
}

async function closeDetail() {
  const key = selectedKey.value
  if (!key) return
  noteEditing.value = false
  transitioningKey.value = key
  await nextTick()
  await withViewTransition(() => {
    selectedKey.value = null
  })
  transitioningKey.value = null
}

/** 反向索引行 / 归因链接的落位：详情态下直达目标——同名锚点 .vt-cli-card
 *  让新旧详情交叉淡化（列表在详情态本就卸载，没有第二个锚点）；清单态
 *  则与常规打开同路径 */
async function openToolDetail(key: string) {
  if (selectedKey.value) {
    if (selectedKey.value === key) return
    transitioningKey.value = selectedKey.value
    await nextTick()
    await withViewTransition(() => {
      selectedKey.value = key
    })
    transitioningKey.value = null
  } else {
    await openDetail(key)
  }
}

/** 跨域直达（项目详情「本地工具」行 → 工具详情，App 编排）：直接落详情态。
 *  起点是项目域（工具卡片不在场），没有形变锚点可配对——不走 withViewTransition，
 *  瞬时落位（VT 铁律：跨域切换不引入新形变命名） */
function openToolDetailDirect(key: string) {
  noteEditing.value = false
  transitioningKey.value = null
  selectedKey.value = key
}

/** 侧栏「Agents」分组条目 → 打开该 Agent 的详情（名录条目与列表行点击
 *  同一行为：按名字找到识别出的 Agent 工具条目，走 openToolDetail 形变
 *  落位）。找不到（快照尚未就绪等）静默不动 */
async function openAgentDetail(name: string) {
  const entry = store.tools.find((e) => e.tool.agent_confidence != null && e.tool.name === name)
  if (entry) await openToolDetail(entry.tool.key)
}

/** Esc 关详情（window 级）：WKWebView 点击不保证落焦（AGENTS.md 四坑），
 *  焦点丢回 body 时 pane 根 div 的 keydown 根本收不到——项目域同理走
 *  App 的 document 级 onGlobalKeydown，本域自持同款兜底。
 *  叠层闸门：sheet/确认框开着时 Esc 归它们（各自 isTopmost 仲裁；本监听
 *  注册在先、先触发，须先放行）；备注编辑中的 Esc 由 input 的 .stop 截留。 */
function onWindowKeydown(e: KeyboardEvent) {
  if (e.key !== "Escape") return
  if (
    attrFixOpen.value ||
    uninstallTarget.value ||
    removeTarget.value ||
    updateAllConfirmOpen.value ||
    noteEditing.value
  )
    return
  if (selectedKey.value) {
    e.preventDefault()
    void closeDetail()
  }
}
onMounted(() => {
  window.addEventListener("keydown", onWindowKeydown)
  document.addEventListener("pointerdown", onDocPointerdown)
  document.addEventListener("focusin", onDocFocusin)
  window.addEventListener("pointerup", resetMousePressFlag)
  window.addEventListener("pointercancel", cancelPressState)
})
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onWindowKeydown)
  document.removeEventListener("pointerdown", onDocPointerdown)
  document.removeEventListener("focusin", onDocFocusin)
  window.removeEventListener("pointerup", resetMousePressFlag)
  window.removeEventListener("pointercancel", cancelPressState)
})

defineExpose({
  checkAll,
  rescan,
  closeDetail,
  openToolDetail,
  openToolDetailDirect,
  openAgentDetail,
  confirmUninstallSelected,
  confirmRemoveSelected,
  toggleIgnoreSelected,
  togglePinSelected,
  markAgentSelected,
  markToolSelected,
  clearKindSelected,
  openSelectedTerminal,
  openSelectedRegistry,
  revealSelected,
})
</script>

<template>
  <!-- 区域键盘模型（对齐项目画廊）：pane 根持有 tabindex + data-tools-region，
       方向键/⌘A/Enter 只在焦点位于本区域时生效；gallery-unfocused/is-pressing
       复用画廊的失焦置灰/防闪类（CSS 按 [data-row-id] 行的 is-selected/
       row-selected 生效，与项目域同一套视觉语言）。Esc 走 window 级
       onWindowKeydown -->
  <div
    data-tools-region
    tabindex="0"
    class="relative flex min-h-0 min-w-0 flex-1 flex-col focus:outline-none"
    :class="{ 'gallery-unfocused': !toolsFocused, 'is-pressing': pressSuppress }"
    @keydown="onToolsKeydown"
    @focusin="onToolsFocusin"
    @click="onPaneClick"
  >
    <!-- 工具详情：与清单互斥渲染（对齐 App 画廊↔ServiceDetail 模式）——
         内容层 token 是 vibrancy 半透明色，叠加式浮层会把清单透出来叠字，
         必须让清单卸载、详情独占文档流。形变锚点 .vt-cli-card 与卡片同组，
         卡片岛底色 bg-card-bg 对齐 ServiceDetail（详情占满内容区） -->
    <div
      v-if="selected"
      class="vt-cli-card flex h-full min-h-0 w-full select-text flex-col bg-card-bg"
      role="dialog"
      :aria-label="selected.tool.name"
    >
      <!-- 详情页头（v6 dheadrow，2026-09-29 动作归位）：左列身份（20px 名称 +
           状态胶囊 + 紧邻版本——版本与状态是一件事的两半，分居两端会让人来回
           对读，2026-09-21 验收；+ 简介行），右上动作组（图标+文字双编码，
           与下方右栏右缘对齐成"右=动作与产物"地带）。动作行在卡片↔详情形变
           切换路径上——落位瞬时，只保留 hover 的 transition-colors -->
      <div class="shrink-0 px-6 pt-4 pb-3 lg:px-8">
        <div class="flex items-start justify-between gap-6">
          <div class="min-w-0">
            <div class="flex min-w-0 items-center gap-3">
              <div
                data-parity="detail-title"
                class="truncate text-[20px] leading-tight font-bold tracking-tight text-ink"
                :title="selected.tool.name"
              >
                {{ selected.tool.name }}
              </div>
              <!-- 缺失态（0.9.1 ④）：warn 徽标顶替状态胶囊——这一刻最重要的事实
                   是"CLI 不在了"，版本四态退位；动作行不出更新/检查（下方 computed） -->
              <span
                v-if="selected.tool.cli_missing"
                class="inline-flex shrink-0 items-center gap-[6px] text-[12.5px] font-semibold text-status-warning-deep"
              >
                <span class="h-[7px] w-[7px] rounded-full bg-status-warning" />
                {{ t("cli.missingBadge") }}
              </span>
              <!-- 详情页头允许胶囊（DESIGN-SPEC：单页最重要状态的唯一位置）；规格对齐
                   StatusBadge。无更新源的工具没有可陈述的状态——不显示（不留"未检查"谎话） -->
              <span
                v-else-if="selected.status"
                class="inline-flex shrink-0 items-center gap-[6px] rounded-full py-[4px] pl-[8px] pr-[10px] text-[12.5px] font-semibold"
                :class="[
                  STATUS_META[selected.status].dot === 'bg-accent'
                    ? 'bg-accent-wash text-accent'
                    : STATUS_META[selected.status].dot === 'bg-status-running'
                      ? 'bg-running-wash text-status-running-deep'
                      : 'bg-fill-active text-ink-muted',
                ]"
              >
                <span class="h-[7px] w-[7px] rounded-full" :class="STATUS_META[selected.status].dot" />
                {{ t(STATUS_META[selected.status].label) }}
              </span>
              <!-- 版本紧随胶囊：具体数字承接"有没有新版本"；只有新版箭头用 accent
                   （缺失条目不带更新箭头——没有可去的"新版"） -->
              <span class="shrink-0 whitespace-nowrap font-mono text-[12px]">
                <template
                  v-if="!selected.tool.cli_missing && selected.status === 'update_available' && selected.tool.latest"
                >
                  <span class="text-ink-secondary">{{ selected.tool.version ?? t("cli.versionUnknown") }}</span>
                  <span class="text-ink-muted"> → </span>
                  <span class="font-semibold text-accent">{{ selected.tool.latest }}</span>
                </template>
                <template v-else-if="selected.tool.version">{{ selected.tool.version }}</template>
                <template v-else><span class="text-ink-muted">{{ t("cli.versionUnknown") }}</span></template>
              </span>
            </div>
            <!-- 简介行（registry description，server 查回后写入；无则不渲染） -->
            <p
              v-if="selected.tool.description"
              class="mt-1.5 truncate text-[12.5px] text-ink-secondary"
              :title="selected.tool.description"
            >
              {{ selected.tool.description }}
            </p>
            <!-- 缺失说明（0.9.1 ④）：同清单副行的一句话——没装无可更新/卸载，
                 详情里 login/MCP 等配置事实照常在探 -->
            <p
              v-if="selected.tool.cli_missing"
              class="mt-1 text-[12px] leading-relaxed text-status-warning-deep"
            >
              {{ t("cli.missingNote") }}
            </p>
          </div>
          <!-- 动作行（对象级高频，取代"命令驻标题栏"旧模型）：更新（仅有新版本时，
               排首位，**accent 实底主按钮**——2026-10-05 用户裁定，对齐
               detail-fix.html 的 .btn.pri；几何与其余按钮一致不自涨一号）→
               检查更新（无更新源工具不出）。Finder 显示在工具域是低频排查动作
               （2026-09-29 频率归位对调）→ 收 TitleBar ⋯ 菜单；低频/破坏性动作
               同样在 ⋯ 菜单。执行中按钮内转 spinner -->
          <div
            data-parity="detail-actions"
            class="flex shrink-0 flex-wrap items-center justify-end gap-2 pt-px"
          >
            <button
              v-if="detailCanUpdate"
              type="button"
              class="flex h-7 items-center justify-center gap-[5px] rounded-[6px] bg-accent px-3 text-[12.5px] font-medium text-white transition-colors hover:opacity-90 disabled:pointer-events-none disabled:opacity-40"
              :disabled="detailUpdating"
              @click="updateSelected()"
            >
              <Loader2 v-if="detailUpdating" class="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
              <ArrowDownToLine v-else class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("cli.update") }}
            </button>
            <button
              v-if="detailCanCheck"
              type="button"
              class="btn-secondary"
              :disabled="detailChecking || detailUpdating"
              @click="checkOneSelected()"
            >
              <Loader2 v-if="detailChecking" class="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
              <RefreshCw v-else class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("cli.checkUpdates") }}
            </button>
          </div>
        </div>
      </div>

      <!-- 信息块 fgrid + 右栏（ServiceDetail 同款滚动区；页面承载信息与对象级动作，
           TitleBar 只留记录级管理） -->
      <div data-parity="detail-scroll" class="min-h-0 flex-1 overflow-x-hidden overflow-y-auto px-6 pb-8 lg:px-8">
        <div class="flex items-start gap-6">
        <section class="min-w-0 max-w-[700px] flex-1">
          <!-- 基础信息 fgrid（v6 迁移定稿）：标签骑值上的两列网格——每格自成单元、
               格间只留白无行间分隔线（避免"同行成组"误读）、整块上下 hairline 界定；
               短事实两列成对（包名|来源 / 安装于|License / 归因|备注 / 识别方式|仓库 /
               检查命令|升级命令 / 文件大小|代码签名），长值（包含命令/可执行文件路径）
               .wide 跨列收尾；不重复页头已说的名称/版本 -->
          <div data-parity="detail-fgrid" class="fgrid">
            <div class="fcell">
              <small>{{ t("cli.infoPackage") }}</small>
              <div v-if="selected.tool.package" class="fval mono flex min-w-0 items-baseline gap-2">
                <span class="min-w-0 break-all text-ink">{{ selected.tool.package }}</span>
                <!-- registry 链接随值走（原右栏包卡撤并，2026-09-27 高度平衡） -->
                <a
                  v-if="registryLink"
                  :href="registryLink"
                  class="shrink-0 text-[11.5px] text-accent hover:underline"
                  :title="t('cli.viewRegistry', { source: t(cliSourceMeta(selected.tool.source).label) })"
                  @click.prevent="openRegistry"
                >↗</a>
              </div>
              <div v-else class="fval">{{ t("cli.noBinaryPackage") }}</div>
            </div>
            <div class="fcell">
              <small>{{ t("cli.infoSource") }}</small>
              <div class="fval">{{ t(cliSourceMeta(selected.tool.source).label) }}</div>
            </div>
            <div class="fcell">
              <small>{{ t("cli.infoInstalled") }}</small>
              <div class="fval">{{ relDate(selected.tool.installed_at_ms) }}</div>
            </div>
            <!-- License（registry 查回；有值才渲染） -->
            <div v-if="selected.tool.license" class="fcell">
              <small>{{ t("cli.infoLicense") }}</small>
              <div class="fval">{{ selected.tool.license }}</div>
            </div>
            <div class="fcell">
              <small>{{ t("cli.infoAttrib") }}</small>
              <div class="fval flex min-w-0 items-baseline gap-2">
                <!-- 归因即点即改（备注同款交互语言）：点击值区打开修正 sheet——
                     归因的编辑器是三选一表单，用 sheet 承载而非行内输入；
                     hover 底色微亮与备注行同款。值区后随 ↗ 链接（registry 链接
                     同款形制）：归因到识别名录中的 Agent 时跳该 Agent 详情
                     （同域，与修正入口并存不互斥） -->
                <button
                  type="button"
                  class="focus-ring -mx-1 w-fit max-w-full rounded-[6px] px-1 text-left hover:bg-fill-hover"
                  :title="t('cli.attribEditHint')"
                  @click="openAttrFix()"
                >
                  {{ attribDetail(selected.tool) }}
                </button>
                <a
                  v-if="attribAgentKey(selected.tool)"
                  :href="`#agent-${attribAgentKey(selected.tool)}`"
                  class="shrink-0 text-[11.5px] text-accent hover:underline"
                  :title="t('cli.attribViewAgent')"
                  @click.prevent="openAttribAgent()"
                >↗</a>
              </div>
            </div>
            <div class="fcell">
              <small>{{ t("cli.infoNote") }}</small>
              <div class="fval">
                <!-- 备注即点即编：点击值区直接进入输入（自动聚焦），失焦/回车保存、Esc 放弃 -->
                <button
                  v-if="!noteEditing"
                  type="button"
                  class="focus-ring w-fit max-w-full rounded-[6px] px-1 text-left"
                  :class="selected.note ? '-mx-1 hover:bg-fill-hover' : 'text-[12px] text-accent hover:opacity-80'"
                  :title="selected.note || t('cli.noteHint')"
                  @click="startNoteEdit(selected)"
                >
                  {{ selected.note || t("cli.noteHint") }}
                </button>
                <input
                  v-else
                  ref="noteInputRef"
                  v-model="noteDraft"
                  type="text"
                  class="field-input h-7 w-full max-w-[420px] text-[12px]"
                  :placeholder="t('cli.notePlaceholder')"
                  @blur="saveNote"
                  @keydown.enter.prevent="saveNote"
                  @keydown.esc.stop.prevent="cancelNoteEdit"
                />
              </div>
            </div>
            <!-- 识别方式（Agent 识别的证据来源；名录/人工两态才渲染——None 与
                 遗留 sniffed（首扫降级前的旧缓存窗口值）不渲染，未知留尊严） -->
            <div
              v-if="selected.tool.agent_confidence && selected.tool.agent_confidence in AGENT_CONF_LABEL"
              class="fcell"
            >
              <small>{{ t("cli.infoAgentConfidence") }}</small>
              <div class="fval">{{ t(AGENT_CONF_LABEL[selected.tool.agent_confidence]) }}</div>
            </div>
            <!-- 登录态（Agent 元数据探测，引擎 agent_meta.rs）：识别为 Agent 且
                 已探得（true/false）才渲染——配置文件缺失（凭据可能在 Keychain
                 等）= undefined 不渲染（未知留尊严，色点+文字语言同代码签名行） -->
            <div
              v-if="selected.tool.agent_confidence != null && selected.tool.login_state != null"
              class="fcell"
            >
              <small>{{ t("cli.infoLoginState") }}</small>
              <div
                class="fval inline-flex items-center gap-[6px]"
                :class="selected.tool.login_state ? 'text-status-running-deep' : 'text-ink-muted'"
              >
                <span
                  class="h-[7px] w-[7px] shrink-0 rounded-full"
                  :class="selected.tool.login_state ? 'bg-status-running' : 'bg-ink-muted'"
                />
                {{ t(selected.tool.login_state ? "cli.loggedIn" : "cli.loggedOut") }}
              </div>
            </div>
            <!-- 版本来源仓库（安装来源与版本来源解耦）：无注册表源的工具配上
                 仓库地址即获得 GitHost 版本追踪；自动层推断值可直接改写覆盖 -->
            <div v-if="selected.repo_url || !selected.checkable" class="fcell">
              <small>{{ t("cli.infoRepo") }}</small>
              <div class="fval mono">
                <span v-if="cmdEditing !== 'repo'" class="flex min-w-0 items-baseline gap-2">
                  <button
                    type="button"
                    class="focus-ring w-fit min-w-0 max-w-full truncate rounded-[6px] px-1 text-left"
                    :class="selected.repo_url ? '-mx-1 hover:bg-fill-hover' : 'text-[12px] text-accent hover:opacity-80'"
                    :title="selected.repo_url || t('cli.repoHint')"
                    @click="startCmdEdit('repo')"
                  >
                    {{ selected.repo_url || t("cli.repoHint") }}
                  </button>
                  <!-- releases 链接随值走（原右栏仓库卡撤并） -->
                  <a
                    v-if="repoLink"
                    :href="repoLink"
                    class="shrink-0 text-[11.5px] text-accent hover:underline"
                    :title="t('cli.viewReleases')"
                    @click.prevent="openRepoLink"
                  >↗</a>
                </span>
                <input
                  v-else
                  ref="cmdInputRef"
                  v-model="cmdDraft"
                  type="text"
                  class="field-input h-7 w-full text-[12px]"
                  :placeholder="t('cli.repoHint')"
                  @blur="saveCmdEdit"
                  @keydown.enter.prevent="saveCmdEdit"
                  @keydown.esc.stop.prevent="cmdEditing = null"
                />
              </div>
              <!-- 绑定校验闭环的诚实副文案（P1 循环 C）：有仓库绑定却停在
                   「未检查」= 绑定没查到结果（地址不对/仓库无版本 tag/网络
                   失败同形——git 源失败不写 latest，诚实留「未检查」而不是
                   假装验证过）；绑定后的验证 spinner 期间不显示 -->
              <p
                v-if="selected.repo_url && selected.status === 'not_checked' && !detailChecking"
                class="mt-1 text-[11px] leading-snug text-ink-muted"
              >{{ t("cli.repoNoResult") }}</p>
            </div>
            <!-- 自定义命令配置（即点即编，空串清除）：检查命令只对无更新源工具出现
                 （registry/仓库已是检查通道）；升级命令对一切无包管理器升级通道的
                 来源开放——独立/未知/pipx/go/npx，以及配了仓库地址的工具 -->
            <div v-if="!selected.checkable" class="fcell">
              <small>{{ t("cli.infoCheckCmd") }}</small>
              <div class="fval mono">
                <button
                  v-if="cmdEditing !== 'check'"
                  type="button"
                  class="focus-ring w-fit max-w-full truncate rounded-[6px] px-1 text-left"
                  :class="selected.check_cmd ? '-mx-1 hover:bg-fill-hover' : 'text-[12px] text-accent hover:opacity-80'"
                  :title="selected.check_cmd || t('cli.checkCmdHint')"
                  @click="startCmdEdit('check')"
                >
                  {{ selected.check_cmd || t("cli.checkCmdHint") }}
                </button>
                <input
                  v-else
                  ref="cmdInputRef"
                  v-model="cmdDraft"
                  type="text"
                  class="field-input h-7 w-full text-[12px]"
                  :placeholder="t('cli.checkCmdHint')"
                  @blur="saveCmdEdit"
                  @keydown.enter.prevent="saveCmdEdit"
                  @keydown.esc.stop.prevent="cmdEditing = null"
                />
              </div>
            </div>
            <div v-if="!updateSupported(selected.tool)" class="fcell">
              <small>{{ t("cli.infoUpdateCmd") }}</small>
              <div class="fval mono">
                <button
                  v-if="cmdEditing !== 'update'"
                  type="button"
                  class="focus-ring w-fit max-w-full truncate rounded-[6px] px-1 text-left"
                  :class="selected.update_cmd ? '-mx-1 hover:bg-fill-hover' : 'text-[12px] text-accent hover:opacity-80'"
                  :title="selected.update_cmd || t('cli.updateCmdHint')"
                  @click="startCmdEdit('update')"
                >
                  {{ selected.update_cmd || t("cli.updateCmdHint") }}
                </button>
                <input
                  v-else
                  ref="cmdInputRef"
                  v-model="cmdDraft"
                  type="text"
                  class="field-input h-7 w-full text-[12px]"
                  :placeholder="t('cli.updateCmdHint')"
                  @blur="saveCmdEdit"
                  @keydown.enter.prevent="saveCmdEdit"
                  @keydown.esc.stop.prevent="cmdEditing = null"
                />
              </div>
            </div>
            <!-- 独立安装工具的文件事实（仅 Standalone/Unknown 且无包语义时引擎才
                 填充）：大小来自 fs metadata；签名 codesign 查询——已签名绿点/
                 未签名警告点，不可判定（None）不渲染 -->
            <div v-if="selected.tool.file_size != null" class="fcell">
              <small>{{ t("cli.infoFileSize") }}</small>
              <div class="fval mono">{{ formatFileSize(selected.tool.file_size) }}</div>
            </div>
            <div v-if="selected.tool.code_signed != null" class="fcell">
              <small>{{ t("cli.infoCodeSigned") }}</small>
              <div
                class="fval inline-flex items-center gap-[6px]"
                :class="selected.tool.code_signed ? 'text-status-running-deep' : 'text-status-warning-deep'"
              >
                <span
                  class="h-[7px] w-[7px] shrink-0 rounded-full"
                  :class="selected.tool.code_signed ? 'bg-status-running' : 'bg-status-warning'"
                />
                {{ t(selected.tool.code_signed ? "cli.codeSigned" : "cli.codeUnsigned") }}
              </div>
            </div>
            <!-- 包含命令（owner 2026-09-27 裁定）：首行 = 工具本身，其余 = 同包附带
                 命令；无附带时不占行。原右栏 bins 卡撤并进表；命令清单是长值，
                 .wide 跨列 -->
            <div v-if="(selected.tool.bins?.length ?? 0) > 0" class="fcell wide">
              <small>{{ t("cli.infoBins") }}</small>
              <div class="fval mono leading-relaxed">
                <span>{{ selected.tool.name }}</span>
                <span v-for="binName in selected.tool.bins" :key="binName" class="block text-ink-secondary">{{ binName }}</span>
              </div>
            </div>
            <!-- 可执行文件（长路径）：跨两列收尾——两列短格 → 一条长尾的节奏。
                 纯文本可框选（2026-10-12 一键复制退役，复制走鼠标框选） -->
            <div class="fcell wide">
              <small>{{ t("cli.infoPath") }}</small>
              <div class="fval mono text-ink">{{ selected.tool.path || "—" }}</div>
            </div>
          </div>

          <!-- 被项目使用（Tools×Projects 依赖索引）：used_by 有值才渲染——
               None / 空数组 = 没有已登记项目把它装进依赖（引擎每轮扫描重算），
               不出空态不出引导语。行 = 文件夹图标 + 项目名，点击经 App 编排
               跨域跳该项目详情（瞬时落位）；载荷带稳定 id（App 按 id 解析，
               name 只管展示，旧档形态无 id 回落按名） -->
          <div v-if="(selected.tool.used_by?.length ?? 0) > 0" class="mt-5">
            <h3 class="mb-2 text-[12px] font-semibold text-ink-muted">{{ t("cli.usedByTitle") }}</h3>
            <div class="overflow-hidden rounded-[10px] border-[0.5px] border-hairline bg-panel-bg">
              <button
                v-for="project in selected.tool.used_by ?? []"
                :key="project.id ?? project.name"
                type="button"
                class="focus-ring flex w-full min-w-0 cursor-pointer items-center gap-2.5 border-b-[0.5px] border-hairline px-4 py-2.5 text-left transition-colors last:border-b-0 hover:bg-fill-hover"
                :title="t('cli.usedByJump', { name: project.name })"
                @click="emit('open-project', project)"
              >
                <Folder class="h-3.5 w-3.5 shrink-0 text-ink-muted" aria-hidden="true" />
                <span class="min-w-0 flex-1 truncate text-[13px] font-medium text-ink">{{ project.name }}</span>
                <ChevronRight class="h-3 w-3 shrink-0 text-ink-muted" aria-hidden="true" />
              </button>
            </div>
          </div>

          <!-- MCP 挂载（Agent 元数据探测，独立区块；fgrid 后、反向索引前）：
               识别为 Agent 且 mcp_servers 有值才渲染——undefined（未适配/无配置
               文件）不渲染；Some([]) 渲染区块 + 诚实空态。行 = server 名（mono），
               名单含 noterm = 该 Agent 已接入 NoTerm（自举通道：我们自己的
               MCP server 挂进去的，权威数据点）→ 右缘 accent 文字徽标
               （密集区禁胶囊） -->
          <div
            v-if="selected.tool.agent_confidence != null && selected.tool.mcp_servers != null"
            class="mt-5"
          >
            <h3 class="mb-2 text-[12px] font-semibold text-ink-muted">{{ t("cli.mcpMounts") }}</h3>
            <!-- 无填充列表（2026-09-30 detail-fix 裁定）：行间只用发丝线、
                 与左栏字段区同一套处理——灰底框堆叠让 Commands 失去强调；
                 图标 = 16px 小符号位，不再整行色块 -->
            <div v-if="(selected.tool.mcp_servers?.length ?? 0) > 0">
              <div
                v-for="server in selected.tool.mcp_servers ?? []"
                :key="server"
                class="flex items-center gap-2.5 border-b-[0.5px] border-hairline py-2.5 last:border-b-0"
              >
                <span class="flex h-4 w-4 shrink-0 items-center justify-center rounded-[4px] bg-panel-bg" aria-hidden="true">
                  <Package class="h-2.5 w-2.5 text-ink-muted" />
                </span>
                <span class="min-w-0 flex-1 truncate font-mono text-[12px] text-ink">{{ server }}</span>
                <span
                  v-if="server === 'noterm'"
                  class="shrink-0 text-[11px] font-medium text-accent"
                >{{ t("cli.mcpNoterm") }}</span>
              </div>
            </div>
            <p v-else class="text-[12px] text-ink-muted">{{ t("cli.mcpEmpty") }}</p>
          </div>

          <!-- 版本历史时间线（v6 .tl 形态）：version_history 有值才渲染——
               brew/git 源没有逐版发布时间，引擎恒 None（诚实降级，不拿安装
               时间冒充发布时间）。行 = 版本号(mono 600) + 相对时间(muted) +
               标记（当前安装=中性 / 首位且≠当前=最新 accent 文字）；左侧色点 +
               竖连线（末行无连线）。条目服务端 8 条封顶。无填充直铺页面
               （2026-10-05 用户裁定，对齐右栏容器策略的列表类 tier——时间线
               自带色点与连线，灰底盒只会把它从页面里割出来）；max-h 兜底
               可滚（8 条 ×28px 内常不触发；滚动条隐藏是全局约定） -->
          <div v-if="(selected.tool.version_history?.length ?? 0) > 0" class="mt-5">
            <h3 class="mb-2 text-[12px] font-semibold text-ink-muted">
              {{ t("cli.versionHistory") }}
            </h3>
            <div class="max-h-[288px] overflow-y-auto">
              <div
                v-for="(point, i) in selected.tool.version_history ?? []"
                :key="point.version"
                class="flex gap-2.5"
              >
                <!-- 色点 + 连线列（.tldot）：点按标记着色，连线 hairline、末行断开。
                     w-px 而非 0.5px：hairline 本就是 16% 透明度，1px 同等视觉重量，
                     且 DPR 1（e2e）下 0.5px 元素宽度会塌陷成 0 -->
                <div class="flex flex-col items-center" aria-hidden="true">
                  <span class="mt-[5px] h-2 w-2 shrink-0 rounded-full" :class="histDot(histMark(point, i))" />
                  <span
                    v-if="i < (selected.tool.version_history?.length ?? 0) - 1"
                    class="my-[3px] w-px flex-1 bg-hairline"
                  />
                </div>
                <!-- 末行收紧行距（pb-1）用条件类而不是 last: 变体——body div 是
                     行内的最后一个子元素，last: 在每一行都命中（踩过：全线行距
                     塌成 4px，连线被挤没） -->
                <div
                  class="min-w-0 flex-1"
                  :class="i === (selected.tool.version_history?.length ?? 0) - 1 ? 'pb-1' : 'pb-3.5'"
                >
                  <span class="font-mono text-[12.5px] font-semibold text-ink">{{ point.version }}</span>
                  <span class="ml-2 text-[11.5px] text-ink-muted">{{ relDate(histTimeMs(point.iso_time)) }}</span>
                  <span
                    v-if="histMark(point, i) === 'latest'"
                    class="ml-2 text-[11px] font-medium text-accent"
                  >{{ t("cli.tlLatest") }}</span>
                  <span
                    v-else-if="histMark(point, i) === 'current'"
                    class="ml-2 text-[11px] font-medium text-ink-secondary"
                  >{{ t("cli.tlCurrent") }}</span>
                </div>
              </div>
            </div>
          </div>

          <!-- 由此 Agent 安装的工具（识别为 Agent 的工具详情专属）：归因数据
               的反向索引（AttributionKind=agent 且上报名匹配），行可点跳该
               工具详情（同域，详情→详情直接形变落位）。空态诚实陈述，
               不留引导语 -->
          <div v-if="selected.tool.agent_confidence != null" class="mt-5">
            <h3 class="mb-2 text-[12px] font-semibold text-ink-muted">{{ t("cli.installedByAgent") }}</h3>
            <div v-if="installedByAgent.length > 0">
              <button
                v-for="e in installedByAgent"
                :key="e.tool.key"
                type="button"
                class="focus-ring flex w-full min-w-0 cursor-pointer items-baseline gap-3 border-b-[0.5px] border-hairline py-2.5 text-left transition-colors last:border-b-0 hover:bg-fill-hover"
                :title="e.tool.name"
                @click="openToolDetail(e.tool.key)"
              >
                <span class="min-w-0 flex-1 truncate text-[13px] font-medium text-ink">{{ e.tool.name }}</span>
                <span class="shrink-0 text-[11px] text-ink-muted">{{ t(cliSourceMeta(e.tool.source).label) }}</span>
                <span class="w-[110px] shrink-0 truncate text-right font-mono text-[11px] text-ink-secondary">
                  <template v-if="e.tool.version">{{ e.tool.version }}</template>
                  <template v-else>{{ t("cli.versionUnknown") }}</template>
                </span>
              </button>
            </div>
            <p v-else class="text-[12px] text-ink-muted">{{ t("cli.installedByEmpty") }}</p>
          </div>
        </section>

 <!-- 右栏 = 动作与制品区（对齐 DetailLiveRail 卡片语言，统一 410px（主:右=4:3））：
             动作输出 / 常用指令（可复制）/ 帮助手册（v6 自 TitleBar 迁入的折叠卡，
             按需执行 --help）。三样皆无时整栏不渲染，左表自然全宽 -->
        <aside
          v-if="
            railCommands.length > 0 ||
            visibleActionLog ||
            selected.tool.path
          "
          class="flex w-[410px] min-w-0 shrink-0 flex-col gap-3"
        >
          <!-- 动作输出（更新/卸载/自定义命令）：置顶——执行期是右栏最要紧的
               内容；执行中标题带 spinner，结束保留终态供回看 -->
          <section
            v-if="visibleActionLog"
            class="rounded-[10px] border-[0.5px] border-hairline bg-panel-bg px-4 py-3"
          >
            <h3 class="mb-2 flex items-center gap-1.5 text-[12px] font-semibold text-ink-muted">
              {{ t("cli.actionLogTitle") }}
              <span class="inline-flex items-center gap-1 text-[11px] font-normal text-ink-secondary">
                <Loader2
                  v-if="visibleActionLog.running"
                  class="h-3 w-3 animate-spin"
                  aria-hidden="true"
                />
                {{ t(ACTION_KIND_LABEL[visibleActionLog.kind] ?? "cli.update") }}
                <template v-if="visibleActionLog.ok === false">
                  <span aria-hidden="true">·</span>
                  <span class="text-status-error-deep">{{ t("cli.actionFailed") }}</span>
                </template>
              </span>
              <!-- 失败卡可手动关闭（排查完就收走；下次动作自动回来） -->
              <button
                v-if="visibleActionLog.ok === false"
                type="button"
                class="focus-ring ml-auto shrink-0 rounded-[6px] p-0.5 text-ink-muted transition-colors hover:text-ink"
                :title="t('common.close')"
                :aria-label="t('common.close')"
                tabindex="-1"
                @click.stop="selectedKey && store.dismissActionLog(selectedKey)"
              >
                <X class="h-3.5 w-3.5" />
              </button>
            </h3>
            <div
              ref="actionLogBox"
              class="max-h-40 overflow-y-auto rounded-[6px] bg-card-bg p-2.5 font-mono text-[11px] leading-relaxed break-all whitespace-pre-wrap text-ink select-text"
            >{{ visibleActionLog.text || "—" }}</div>
          </section>
          <section v-if="railCommands.length > 0" class="rounded-[10px] bg-panel-bg p-4">
            <h3 class="mb-3 text-[13px] font-semibold text-ink">{{ t("cli.cmdCard") }}</h3>
            <!-- label 上 value 下（2026-10-05 detail-fix 裁定，对齐 .panel/.cmd：
                 标签 11px muted、命令行白底圆角——行本身即点击目标：点击框选整行
                 并复制，选区即反馈，不再出现复制图标 -->
            <div v-for="row in railCommands" :key="row.label" class="mb-3 last:mb-0">
              <div class="mb-1 text-[11px] text-ink-muted">{{ row.label }}</div>
              <div
                role="button"
                tabindex="0"
                class="select-text focus-ring cursor-pointer break-all rounded-[6px] bg-card-bg px-2.5 py-[7px] font-mono text-[12px] text-ink"
                :title="t('detail.clickCopy')"
                @click="selectAndCopyRow($event, row.cmd)"
                @keydown.enter.prevent="selectAndCopyRow($event, row.cmd)"
                @keydown.space.prevent="selectAndCopyRow($event, row.cmd)"
              >
                {{ row.cmd }}
              </div>
            </div>
          </section>
          <!-- 帮助手册折叠卡（v6：自 TitleBar 📖 迁入右栏）：点击实时执行
               --help → -h → help 三通道拉全文（不缓存，重开重拉），再点收起；
               无路径的 pending 存根不给入口 -->
          <!-- 长内容、低频查阅的辅助信息（2026-09-30 detail-fix 裁定）：
               不用卡片容器——顶部分隔线 + 小标题，正文直铺页面背景，
               消除"灰底里套灰底"；整页唯一强调容器留给常用指令 -->
          <section v-if="selected.tool.path" class="border-t-[0.5px] border-hairline pt-3">
            <button
              type="button"
              class="focus-ring -mx-1 flex w-[calc(100%+8px)] items-center gap-1.5 rounded-[6px] px-1 py-0.5 text-left"
              :aria-expanded="helpManual?.key === selected.tool.key"
              @click="toggleHelpManual()"
            >
              <h3 class="text-[12px] font-semibold text-ink-muted">{{ t("cli.helpManual") }}</h3>
              <span class="text-[11px] text-ink-muted">{{ t("cli.helpOnDemand") }}</span>
              <Loader2
                v-if="helpManual?.loading"
                class="ml-auto h-3 w-3 shrink-0 animate-spin text-ink-muted"
                aria-hidden="true"
              />
              <ChevronDown
                v-else
                class="ml-auto h-3.5 w-3.5 shrink-0 text-ink-muted transition-transform"
                :class="helpManual ? 'rotate-180' : ''"
                aria-hidden="true"
              />
            </button>
            <div
              v-if="helpManual && !helpManual.loading"
              class="mt-2 max-h-72 overflow-y-auto font-mono text-[11.5px] leading-[1.7] break-words whitespace-pre-wrap text-ink select-text"
            >
              <template v-if="helpManual.failed">{{ t("cli.helpUnavailable") }}</template>
              <template v-else>{{ helpManual.text }}</template>
            </div>
          </section>
        </aside>
        </div>
      </div>
    </div>

    <!-- 扫描中（首次清单未就绪 ≠ 空结果，不能闪"未发现工具"误导） -->
    <div
      v-else-if="store.tools.length === 0 && (store.scanning || !store.loaded)"
      class="flex flex-1 items-center justify-center p-8"
    >
      <div class="flex flex-col items-center gap-2 text-center">
        <Loader2 class="h-6 w-6 animate-spin text-ink-muted" :stroke-width="1.5" />
        <div class="text-[13px] font-medium text-ink-secondary">{{ t("cli.scanning") }}</div>
        <p class="text-[12px] text-ink-muted">{{ t("cli.scanningHint") }}</p>
      </div>
    </div>

    <!-- 空结果（扫完仍空 / 域内空 / 筛选搜索无命中）。批量运行/结果态例外：
         结果行是成功/失败的唯一反馈通道（成功零 toast）——可更新集被批清空后
         视图虽空，条仍钉在顶部常驻，不让空态把结果行顶掉 -->
    <div
      v-else-if="filtered.length === 0 && !(updateBarVisible && updateBarModel)"
      class="flex flex-1 items-center justify-center p-8"
    >
      <div class="flex flex-col items-center gap-1.5 text-center">
        <div class="mb-3 flex h-12 w-12 items-center justify-center rounded-[10px] bg-fill-active text-ink-muted">
          <Wrench class="h-6 w-6" :stroke-width="1.5" />
        </div>
        <div class="text-[13px] font-medium text-ink-secondary">{{ emptyState.title }}</div>
        <p v-if="emptyState.hint" class="text-[12px] text-ink-muted">{{ emptyState.hint }}</p>
      </div>
    </div>

    <!-- 卡片网格（规格对齐 ProjectCard：150px 等高、hairline、hover 只加阴影加深边）。
         区域键盘模型：卡片自身不可聚焦（画廊同款），方向键经 pane 根游标选中，
         Enter 进详情；⌘/⇧ 点击多选，普通点击进详情。
         Update all 条（0.9.1 ②）钉在滚动区之上——运行/结果态不随清单滚走 -->
    <div v-else-if="props.viewForm === 'card'" class="flex min-h-0 min-w-0 flex-1 flex-col">
      <UpdateAllBar
        v-if="updateBarVisible && updateBarModel"
        :model="updateBarModel"
        data-parity="update-bar"
        class="mx-3 mt-3"
        @run="requestUpdateAll"
      />
      <div
        class="@container min-h-0 flex-1 overflow-y-auto p-3 [mask-image:linear-gradient(to_bottom,transparent_0,black_10px,black_calc(100%-10px),transparent)]"
      >
      <div
        data-tools-grid
        class="grid grid-cols-1 gap-3.5 @[460px]:grid-cols-2 @[720px]:grid-cols-3"
      >
        <article
          v-for="entry in filtered"
          :key="entry.tool.key"
          data-parity="card"
          class="flex min-h-[150px] cursor-pointer flex-col justify-between overflow-hidden rounded-[10px] border-[0.5px] border-hairline bg-card-bg p-4 transition-[box-shadow,border-color] duration-150 hover:border-hairline-strong hover:shadow-[var(--nt-shadow-card-hover)] focus-visible:border-hairline-strong focus-visible:shadow-[var(--nt-shadow-card-hover)] focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
          :class="[
            entry.status === 'ignored' ? 'opacity-55' : '',
            transitioningKey === entry.tool.key ? 'vt-cli-card' : '',
            isSelected(entry.tool.key) ? 'is-selected' : '',
          ]"
          :aria-label="entry.tool.name"
          :data-row-id="entry.tool.key"
          @click="onRowClick(entry, $event)"
          @contextmenu.prevent.stop="onToolContext(entry)"
        >
          <div>
            <div class="mb-3 flex items-start justify-between gap-2">
              <p data-parity="card-title" class="flex min-w-0 items-center gap-[5px] text-[14px] font-semibold text-ink" :title="entry.tool.path">
                <!-- 卡片网格内各行独立，置顶图标仅在置顶时出现（列表行的固定位
                     是为跨行对齐，卡片没有跨行基线，空槽只会显得费解） -->
                <Pin v-if="entry.pinned" class="h-[11px] w-[11px] shrink-0 text-ink-muted" aria-hidden="true" />
                <span class="truncate">{{ entry.tool.name }}</span>
              </p>
              <span
                v-if="busyLabel(entry.tool.key)"
                class="inline-flex shrink-0 items-center gap-[5px] whitespace-nowrap text-[11px] font-medium text-ink-secondary"
              >
                <Loader2 class="h-3 w-3 animate-spin" aria-hidden="true" />
                {{ t(busyLabel(entry.tool.key) ?? "cli.checking") }}
              </span>
              <!-- 缺失态（0.9.1 ④）：warn 徽标顶替版本四态（cli-tools.html v2
                   配方：warning 点 + warning-deep 文字，密集区色点+文字语言） -->
              <span
                v-else-if="entry.tool.cli_missing"
                class="inline-flex shrink-0 items-center gap-[5px] whitespace-nowrap text-[11px] font-medium text-status-warning-deep"
              >
                <span class="h-[7px] w-[7px] shrink-0 rounded-full bg-status-warning" />
                {{ t("cli.missingBadge") }}
              </span>
              <span
                v-else-if="entry.status"
                class="inline-flex shrink-0 items-center gap-[5px] whitespace-nowrap text-[11px] font-medium"
                :class="STATUS_META[entry.status].labelCls"
              >
                <span class="h-[7px] w-[7px] shrink-0 rounded-full" :class="STATUS_META[entry.status].dot" />
                {{ t(STATUS_META[entry.status].label) }}
              </span>
            </div>
            <!-- 来源 + 版本：label 12px secondary、值 mono 11.5 semibold（项目卡片字段行同规格）；
                 缺失条目版本列不带更新箭头（没有可去的"新版"） -->
            <div class="space-y-1 text-[12px] text-ink-secondary">
              <div class="flex items-center gap-2 overflow-hidden whitespace-nowrap">
                <span class="shrink-0">{{ t(cliSourceMeta(entry.tool.source).label) }}</span>
                <template v-if="entry.tool.cli_missing">
                  <span class="font-mono text-[11.5px] font-semibold text-ink">{{ entry.tool.version ?? t("cli.versionUnknown") }}</span>
                </template>
                <template v-else-if="entry.status === 'update_available' && entry.tool.latest">
                  <span class="font-mono text-[11.5px] font-semibold text-ink">{{ entry.tool.version ?? t("cli.versionUnknown") }}</span>
                  <span class="shrink-0 text-ink-muted">→</span>
                  <span class="font-mono text-[11.5px] font-semibold text-accent">{{ entry.tool.latest }}</span>
                </template>
                <template v-else-if="entry.tool.version">
                  <span class="font-mono text-[11.5px] font-semibold text-ink">{{ entry.tool.version }}</span>
                  <span v-if="!entry.tool.latest" class="shrink-0 text-[11px] text-ink-muted">{{ t(latestSuffixKey(entry)) }}</span>
                </template>
                <span v-else class="shrink-0 text-[11px] text-ink-muted">{{ t("cli.versionUnknown") }}</span>
              </div>
              <!-- 副行备注优先（用户自己写的最重要）；无备注展示安装时间，
                   多命令包附命令数（聚合标识）。缺失 = 人话说明整段顶替
                   （warn 色、窄卡列允许折行——不截断"重装后自动恢复"） -->
              <div
                v-if="entry.tool.cli_missing"
                class="whitespace-normal text-[11px] leading-[16px] text-status-warning-deep"
                :title="t('cli.missingNote')"
              >
                {{ t("cli.missingNote") }}
              </div>
              <div
                v-else
                class="truncate text-[11px] leading-[16px]"
                :class="entry.note ? 'text-ink-secondary' : 'text-ink-muted'"
                :title="entry.note || t('cli.installedOn', { when: relDate(entry.tool.installed_at_ms) })"
              >
                <template v-if="entry.note">{{ entry.note }}</template>
                <template v-else>
                  {{ t("cli.installedOn", { when: relDate(entry.tool.installed_at_ms) }) }}<template v-if="(entry.tool.bins?.length ?? 0) > 0"> · {{ t("cli.binsHint", { n: (entry.tool.bins?.length ?? 0) + 1 }) }}</template>
                </template>
              </div>
            </div>
          </div>

          <!-- 操作行：共享 .control-btn（v5 §6 中性钮）+ 归因（推断/未知不上卡）。
               归因到识别名录中的 Agent 时整段可点 → 跳该 Agent 详情（同域）；
               .stop 防止触发卡片自身的进详情，静态观感与纯文本一致。
               有新版（或自配升级命令）先出更新钮——卡片上是该工具最高频动作；
               检查次之。两钮不按状态着色（v5 铁律）。
               缺失条目（0.9.1 ④）：无本体可动——更新/检查整组不渲染 -->
          <div class="flex items-center gap-2 pt-2.5">
            <template v-if="!entry.tool.cli_missing">
              <button
                v-if="entry.status === 'update_available' || entry.update_cmd !== undefined"
                type="button"
                class="control-btn"
                :disabled="store.runningActions[entry.tool.key] !== undefined || isBatchBusy(entry.tool.key)"
                :title="t('cli.update')"
                tabindex="-1"
                @click.stop="updateEntry(entry)"
              >
                <Loader2
                  v-if="store.runningActions[entry.tool.key] === 'update' || isBatchBusy(entry.tool.key)"
                  class="h-3.5 w-3.5 animate-spin"
                  aria-hidden="true"
                />
                <ArrowDownToLine v-else class="h-3.5 w-3.5" aria-hidden="true" />
              </button>
              <button
                type="button"
                class="control-btn"
                :disabled="checkingKey !== null || store.runningActions[entry.tool.key] !== undefined || isBatchBusy(entry.tool.key)"
                :title="t('cli.checkUpdates')"
                tabindex="-1"
                @click.stop="checkOne(entry)"
              >
                <Loader2 v-if="checkingKey === entry.tool.key" class="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                <RefreshCw v-else class="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            </template>
            <span class="flex min-w-0 items-center gap-1 truncate text-[11px] text-ink-muted">
              <Sparkles v-if="entry.tool.attribution.kind === 'agent'" class="h-[11px] w-[11px] shrink-0" aria-hidden="true" />
              <button
                v-if="attribAgentKey(entry.tool)"
                type="button"
                class="truncate hover:text-ink hover:underline hover:underline-offset-2"
                :title="t('cli.attribViewAgent')"
                tabindex="-1"
                @click.stop="openToolDetail(attribAgentKey(entry.tool)!)"
              >{{ attribCard(entry.tool) }}</button>
              <span v-else class="truncate">{{ attribCard(entry.tool) }}</span>
            </span>
          </div>
        </article>
      </div>
      </div>
    </div>

    <!-- 列表形态：备忘录式行（圆角 hover 填充、无行间分隔线，对齐项目列表） -->
    <div v-else class="flex min-h-0 min-w-0 flex-1 flex-col">
      <!-- Update all 条（0.9.1 ②）：钉在列头之上，不随清单滚动 -->
      <UpdateAllBar
        v-if="updateBarVisible && updateBarModel"
        :model="updateBarModel"
        data-parity="update-bar"
        class="mx-3 mt-3"
        @run="requestUpdateAll"
      />
      <div class="mx-3 flex shrink-0 items-center gap-4 border-b-[0.5px] border-hairline py-[9px] pl-3 pr-4 text-[11px] font-semibold tracking-[0.2px] text-ink-muted">
        <span class="flex w-[14px] shrink-0 justify-center" aria-hidden="true" />
        <span class="min-w-0 flex-[1.5] truncate">{{ t("cli.colName") }}</span>
        <span class="w-[88px] shrink-0">{{ t("cli.colSource") }}</span>
        <span class="w-[165px] shrink-0">{{ t("cli.colVersion") }}</span>
        <span class="w-[110px] shrink-0">{{ t("cli.colInstaller") }}</span>
      </div>
      <!-- pt-[10px]：mask 顶部 10px 渐隐要落在 padding 上——否则静置时第一行
           被渐隐吃掉一截（2026-09-21 真机验收）；滚动时行穿过渐隐带效果不变。
           listbox + aria-activedescendant 跟随键盘游标（对齐项目列表） -->
      <div
        class="min-h-0 flex-1 overflow-y-auto pt-[10px] [mask-image:linear-gradient(to_bottom,transparent_0,black_10px,black_calc(100%-10px),transparent)]"
        role="listbox"
        :aria-label="t('cli.ariaList')"
        :aria-activedescendant="listCursorId ? `cli-row-${listCursorId}` : undefined"
      >
        <div
          v-for="entry in filtered"
          :id="`cli-row-${entry.tool.key}`"
          :key="entry.tool.key"
          class="mx-3 my-[2px] flex cursor-pointer items-center gap-4 rounded-[8px] py-[10px] pl-3 pr-4 hover:bg-fill-active"
          :class="[
            entry.status === 'ignored' ? 'opacity-55' : '',
            transitioningKey === entry.tool.key ? 'vt-cli-card' : '',
            isSelected(entry.tool.key) ? 'row-selected' : '',
          ]"
          role="option"
          :aria-label="entry.tool.name"
          :aria-selected="isSelected(entry.tool.key)"
          :data-row-id="entry.tool.key"
          @click="onRowClick(entry, $event)"
          @contextmenu.prevent.stop="onToolContext(entry)"
        >
          <span class="flex w-[14px] shrink-0 justify-center" aria-hidden="true">
            <Pin v-if="entry.pinned" class="h-3 w-3 self-center text-ink-muted" />
          </span>
          <span class="flex min-w-0 flex-[1.5] flex-col">
            <span class="flex items-center gap-2 overflow-hidden whitespace-nowrap">
              <span class="truncate text-[12.5px] font-semibold text-ink">{{ entry.tool.name }}</span>
              <span
                v-if="busyLabel(entry.tool.key)"
                class="inline-flex shrink-0 items-center gap-[5px] text-[11px] font-medium text-ink-secondary"
              >
                <Loader2 class="h-3 w-3 animate-spin" aria-hidden="true" />
                {{ t(busyLabel(entry.tool.key) ?? "cli.checking") }}
              </span>
              <!-- 缺失态（0.9.1 ④）：warn 文字徽标顶替版本四态 -->
              <span
                v-else-if="entry.tool.cli_missing"
                class="shrink-0 text-[11px] font-medium text-status-warning-deep"
              >{{ t("cli.missingBadge") }}</span>
              <span
                v-else-if="entry.status"
                class="shrink-0 text-[11px] font-medium"
                :class="STATUS_META[entry.status].labelCls"
              >{{ t(STATUS_META[entry.status].label) }}</span>
            </span>
            <!-- 副行：备注与包名共存（备注是人话、包名是身份，都不该被挤掉）；
                 包名与命令同名时无信息量，省略。两者皆空时整行不渲染——
                 占位空槽会把名称顶得偏离其它列的垂直中线（2026-09-23 验收）。
                 缺失 = 人话说明顶替（warn 色；列表列宽有限，全文走 title） -->
            <span
              v-if="entry.tool.cli_missing"
              class="mt-px h-[13px] truncate text-[11px] leading-[13px] text-status-warning-deep"
              :title="t('cli.missingNote')"
            >
              {{ t("cli.missingNote") }}
            </span>
            <span
              v-else-if="listSubline(entry)"
              class="mt-px h-[13px] truncate text-[11px] leading-[13px] text-ink-muted"
              :class="entry.note ? '' : 'font-mono'"
              :title="listSubline(entry)"
            >
              {{ listSubline(entry) }}
            </span>
          </span>
          <span class="w-[88px] shrink-0 truncate text-[12px] text-ink-secondary">{{ t(cliSourceMeta(entry.tool.source).label) }}</span>
          <span class="w-[165px] shrink-0 truncate font-mono text-[11.5px] text-ink-secondary">
            <template v-if="entry.tool.cli_missing">{{ entry.tool.version ?? t("cli.versionUnknown") }}</template>
            <template v-else-if="entry.status === 'update_available' && entry.tool.latest">
              {{ entry.tool.version }} → <span class="font-semibold text-accent">{{ entry.tool.latest }}</span>
            </template>
            <template v-else-if="entry.tool.version">{{ entry.tool.version }}<span v-if="!entry.tool.latest"> · {{ t(latestSuffixKey(entry)) }}</span></template>
            <template v-else>{{ t("cli.versionUnknown") }}</template>
          </span>
          <span class="flex w-[110px] shrink-0 items-center gap-1 truncate text-[11px] text-ink-muted">
            <Sparkles
              v-if="entry.tool.attribution.kind === 'agent' || entry.tool.attribution.kind === 'manual_ai'"
              class="h-[11px] w-[11px] shrink-0"
              aria-hidden="true"
            />
            {{ t(installerLabel(entry.tool)) }}
          </span>
        </div>
      </div>
    </div>

    <!-- 归因修正 sheet：焦点陷阱/首焦点/Esc/焦点归还由 CliAttrFixSheet 内建
         （useModalFocus + isTopmost，与 ConfirmDialog 同构） -->
    <CliAttrFixSheet
      v-if="attrFixOpen && selected"
      :tool="selected.tool"
      @close="attrFixOpen = false"
      @save="onAttrFixSave"
    />

    <!-- 卸载确认（两步确认的第二步；⋯ 菜单点击是第一步意图） -->
    <ConfirmDialog
      v-if="uninstallTarget"
      :title="t('cli.uninstallTitle', { name: uninstallTarget.tool.name })"
      :body="t('cli.uninstallBody', {
        name: uninstallTarget.tool.name,
        pkg: uninstallTarget.tool.package ?? uninstallTarget.tool.name,
      })"
      :confirm-text="t('cli.uninstall')"
      :cancel-text="t('common.cancel')"
      danger
      @close="uninstallTarget = null"
      @confirm="doUninstall"
    />

    <!-- 独立工具删除确认（两步确认的第二步；⋯ 菜单「删除工具…」是第一步
         意图。danger 形制；文案点明废纸篓可撤销——与卸载的"不可撤销"区分） -->
    <ConfirmDialog
      v-if="removeTarget"
      :title="t('cli.removeTitle', { name: removeTarget.tool.name })"
      :body="t('cli.removeBody')"
      :confirm-text="t('cli.removeConfirm')"
      :cancel-text="t('common.cancel')"
      danger
      @close="removeTarget = null"
      @confirm="doRemove"
    />

    <!-- 全部更新风险确认（0.9.1 ②）：「全部更新」点击后的闸门——三句人话
         说明风险（替换工具本体/个别可能失败/失败保持原版本可重试），确认才
         进入串行运行；accent 形制（批量更新不是破坏性动作，不出 danger 红）。
         取消 / 确认，Escape 与遮罩点击同取消（ConfirmDialog 内建） -->
    <ConfirmDialog
      v-if="updateAllConfirmOpen"
      :title="t('cli.updateAllConfirmTitle', { n: updateAllBatchList.length })"
      :body-lines="updateAllConfirmLines"
      :confirm-text="t('cli.updateAllButton')"
      :cancel-text="t('common.cancel')"
      @close="updateAllConfirmOpen = false"
      @confirm="confirmUpdateAll"
    />
  </div>
</template>
