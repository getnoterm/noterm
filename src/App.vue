<script setup lang="ts">
import { FolderOpen, Rocket } from "@lucide/vue"
import { listen } from "@tauri-apps/api/event"
import { getCurrentWebview } from "@tauri-apps/api/webview"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { ask, open } from "@tauri-apps/plugin-dialog"
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue"
import AddProjectDialog, { type AddProjectForm } from "@/components/AddProjectDialog.vue"
// biome-ignore lint/style/useImportType: 模板运行时组件引用——Biome 看不到 .vue 模板用法，改成 type 导入会让 <CliToolsPane> 静默渲染为空（AGENTS.md 已知坑）
import CliToolsPane from "@/components/CliToolsPane.vue"
import ConfirmDialog from "@/components/ConfirmDialog.vue"
import ProjectCard from "@/components/ProjectCard.vue"
import ProjectListRow from "@/components/ProjectListRow.vue"
import ProjectSidebar, { type SidebarFilter } from "@/components/ProjectSidebar.vue"
import ServiceDetail from "@/components/ServiceDetail.vue"
import SettingsDialog from "@/components/SettingsDialog.vue"
import SubprojectPicker from "@/components/SubprojectPicker.vue"
import type { ContextDomain } from "@/components/TitleBar.vue"
import TitleBar from "@/components/TitleBar.vue"
import ToastHost from "@/components/ToastHost.vue"
import { CLI_SOURCE_GROUP_ORDER, cliSourceMeta } from "@/lib/cliSources"
import { api } from "@/lib/commands"
import { validateForm } from "@/lib/form"
import { initI18n, t } from "@/lib/i18n"
import { type NativeMenuEntry, popupNativeMenu } from "@/lib/nativeMenu"
import { openExternal, revealInFinder } from "@/lib/opener"
import type { ProjectConfig, ServiceSnapshot, SubprojectCandidate } from "@/lib/types"
import { useGallerySelection } from "@/lib/useGallerySelection"
import { withViewTransition } from "@/lib/vt"
import { useCliToolsStore } from "@/stores/clitools"
import type { LogLevel } from "@/stores/logs"
import { systemLog, useLogsStore } from "@/stores/logs"
import { serviceActions, useProjectsStore } from "@/stores/projects"
import { useToastsStore } from "@/stores/toasts"

const projects = useProjectsStore()
const logs = useLogsStore()
const toasts = useToastsStore()
const clitools = useCliToolsStore()

/** 内容域：项目画廊 / CLI 工具清单（Agent 语义并入工具域：侧栏名录分组 +
 *  工具详情的反向索引，2026-09-29 IA 收敛） */
const domain = ref<ContextDomain>("projects")
const toolsFilter = ref("all")
const cliPaneRef = ref<InstanceType<typeof CliToolsPane> | null>(null)

/** 操作结果双通道：日志面板留全量历史，toast 保证不打开日志也能看见 */
function notify(level: LogLevel, msg: string) {
  systemLog(logs, level, msg)
  toasts.push(msg, level === "error" ? "error" : "info")
}

const search = ref("")
const showAddDialog = ref(false)
/** 编辑模式：非空时对话框预填该项目配置，提交走 update 而非 add */
const editingSnapshot = ref<ServiceSnapshot | null>(null)
/** 模板预填：不带 id 的配置（对话框保持"添加"语义，仅预填命令） */
const dialogTemplate = ref<ProjectConfig | null>(null)
/** 容器目录选择器：根目录不可运行但有子项目时，先选子项目再进创建表单 */
const subPick = ref<{ baseDir: string; candidates: SubprojectCandidate[] } | null>(null)
/** 窗口焦点态：选中行高亮在失焦时自动转灰（Finder/Mail 惯例） */
const windowFocused = ref(true)
/** 命令识别来源（"打开已有项目"流程），控制对话框里"已根据 xx 识别"标注 */
const commandSource = ref<string | null>(null)
const dialogSubmitting = ref(false)
const dialogError = ref<string | null>(null)
const activeId = ref<string | null>(null)
/** 正在执行 View Transition 形变的卡片（detail 页与列表卡共用锚点名） */
const transitioningId = ref<string | null>(null)
/** 设置对话框（MCP 接入管理 + 语言切换） */
const settingsOpen = ref(false)

/** 浮岛侧栏开合：偏好持久化，默认展开 */
const sidebarOpen = ref(
  (() => {
    try {
      return localStorage.getItem("noterm.sidebar") !== "hidden"
    } catch {
      return true
    }
  })(),
)

/** CLI 工具详情语境（CliToolsPane 上报；对齐项目详情态：侧栏全屏覆盖让位）。
 *  v6 动作归位后收敛为 ⋯ 菜单/置顶钮所需的最小集；pane 卸载时自清 null，
 *  无需手动复位 */
const cliDetail = ref<{
  name: string
  ignored: boolean
  pinned: boolean
  canTerminal: boolean
  /** 有二进制路径 → ⋯ 菜单「在 Finder 中显示」（2026-09-29 频率归位对调：
   *  工具域低频收菜单；项目域对称地进动作行） */
  canReveal: boolean
  canRegistry: boolean
  canUninstall: boolean
  /** 独立工具可删（Standalone/Unknown 且无包语义）→ ⋯ 菜单「删除工具…」 */
  canRemove: boolean
  /** Agent 标记态（TitleBar ⋯ 菜单据此出 kind 三项之一，2026-09-28 P1-2） */
  agentState: "none" | "auto" | "manual"
} | null>(null)

/** 任一域的详情态：侧栏让位、画廊语境退出（项目详情 = activeSnapshot） */
const sidebarVisible = computed(
  () => sidebarOpen.value && !activeSnapshot.value && !cliDetail.value,
)

/** 工具域列表选中数（CliToolsPane 上报；状态栏「已选 n 项」镜像项目域，pane
 *  卸载时自清 0） */
const cliSelectedCount = ref(0)

function onCliDetailAction(
  id:
    | "uninstall"
    | "remove"
    | "ignore"
    | "pin"
    | "terminal"
    | "reveal"
    | "registry"
    | "markAgent"
    | "markTool"
    | "clearKind",
) {
  const pane = cliPaneRef.value
  if (!pane) return
  if (id === "uninstall") pane.confirmUninstallSelected()
  else if (id === "remove") pane.confirmRemoveSelected()
  else if (id === "ignore") pane.toggleIgnoreSelected()
  else if (id === "pin") pane.togglePinSelected()
  else if (id === "markAgent") pane.markAgentSelected()
  else if (id === "markTool") pane.markToolSelected()
  else if (id === "clearKind") pane.clearKindSelected()
  else if (id === "terminal") pane.openSelectedTerminal()
  else if (id === "reveal") pane.revealSelected()
  else if (id === "registry") pane.openSelectedRegistry()
}

function toggleSidebar() {
  sidebarOpen.value = !sidebarOpen.value
  try {
    localStorage.setItem("noterm.sidebar", sidebarOpen.value ? "shown" : "hidden")
  } catch {
    /* 存储不可用 */
  }
}

/** 侧栏宽度：拖右缘可调，默认/最小 240，上限 320；偏好持久化，双击手柄复位 */
const SIDEBAR_MIN_W = 240
const SIDEBAR_MAX_W = 320
const sidebarWidth = ref(
  (() => {
    try {
      const v = Number(localStorage.getItem("noterm.sidebarWidth"))
      if (Number.isFinite(v) && v > 0) {
        return Math.min(SIDEBAR_MAX_W, Math.max(SIDEBAR_MIN_W, v))
      }
    } catch {
      /* 存储不可用 */
    }
    return SIDEBAR_MIN_W
  })(),
)
const sidebarResizing = ref(false)

function onSidebarDragStart(e: PointerEvent) {
  e.preventDefault()
  sidebarResizing.value = true
  const startX = e.clientX
  const startW = sidebarWidth.value
  const onMove = (ev: PointerEvent) => {
    sidebarWidth.value = Math.min(
      SIDEBAR_MAX_W,
      Math.max(SIDEBAR_MIN_W, startW + (ev.clientX - startX)),
    )
  }
  const onUp = () => {
    sidebarResizing.value = false
    window.removeEventListener("pointermove", onMove)
    window.removeEventListener("pointerup", onUp)
    try {
      localStorage.setItem("noterm.sidebarWidth", String(sidebarWidth.value))
    } catch {
      /* 存储不可用 */
    }
  }
  window.addEventListener("pointermove", onMove)
  window.addEventListener("pointerup", onUp)
}

function resetSidebarWidth() {
  sidebarWidth.value = SIDEBAR_MIN_W
  try {
    localStorage.setItem("noterm.sidebarWidth", String(SIDEBAR_MIN_W))
  } catch {
    /* 存储不可用 */
  }
}

const TEMPLATE_COMMANDS = ["npm run dev", "python3 -m http.server", "cargo run"]

const errorCount = computed(
  () => projects.snapshots.filter((s) => s.state.status === "error").length,
)

/** 全部项目都在运行（更多菜单据此在 Start all / Stop all 间二选一） */
const allRunning = computed(
  () =>
    projects.snapshots.length > 0 && projects.snapshots.every((s) => s.state.status === "running"),
)

/** 侧栏筛选：全部 / 标签 / 技术栈（与搜索叠加过滤） */
const sidebarFilter = ref<SidebarFilter>({ group: "all", value: "all" })

/** 标签分组计数（侧栏尾随数字） */
const tagCounts = computed(() => {
  const map = new Map<string, number>()
  for (const s of projects.snapshots) {
    for (const tag of s.config.tags ?? []) map.set(tag, (map.get(tag) ?? 0) + 1)
  }
  return [...map.entries()]
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => a.name.localeCompare(b.name))
})

/** 技术栈分组计数（引擎探测的 stacks 展开；一项目多栈计入多组） */
const stackCounts = computed(() => {
  const map = new Map<string, number>()
  for (const s of projects.snapshots) {
    const names = new Set((s.config.stacks ?? []).map((st) => st.name))
    for (const name of names) map.set(name, (map.get(name) ?? 0) + 1)
  }
  return [...map.entries()]
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => a.name.localeCompare(b.name))
})

/** 仅看无法启动（状态栏「n 个无法启动」点击切换，点侧栏或再点一次退出）。
 *  不做点击排序（用户裁定低频无用）；行序 = 注册顺序，拖动排序留待后续 */
const errorsOnly = ref(false)

/** CLI 来源分组（候选序与标签统一走 cliSources.ts 权威表；计数来自引擎快照） */
const cliSourceGroups = computed(() => {
  const counts = clitools.sourceCounts
  return CLI_SOURCE_GROUP_ORDER.map((tag) => ({
    tag,
    label: t(cliSourceMeta(tag).label),
    count: counts.get(tag) ?? 0,
  }))
    .filter((g) => g.count > 0)
    .sort((a, b) => b.count - a.count)
})

/** 侧栏点工具域条目：切域 + 应用筛选（点项目域条目时 handleSidebarSelect 里回落 projects）。
 *  切域走 onSwitchDomain 统一收详情（详情态下侧栏导航是常驻出口） */
function handleSidebarToolsSelect(value: string) {
  onSwitchDomain("tools")
  toolsFilter.value = value
}

/** 侧栏域条目切换：只换域，各自保留上次的筛选；详情态下切域先收详情
 *  （详情态全屏，两域内容不能叠）。工具详情开着切去项目域：随 pane 卸载
 *  自清（onUnmounted 上报 null），无需显式收 */
function onSwitchDomain(d: ContextDomain) {
  if (domain.value === d) return
  // 项目详情开着：切去工具域先收项目详情
  if (activeSnapshot.value && d !== "projects") void closeDetail()
  domain.value = d
}

function onCheckCliUpdates() {
  cliPaneRef.value?.checkAll()
}

// ---------- 跨域跳转（Tools×Projects 依赖索引的两个消费方向） ----------
// 纪律：走 App 编排（域切换与详情开合的唯一持有者），瞬时落位——起点域的
// 形变锚点不在场（工具卡片 / 项目卡片都不在屏），不引入新形变命名（VT 铁律）。

/** 工具详情「被项目使用」行 → 项目详情：pane 随 activeSnapshot 落位卸载
 *  （onUnmounted 自清详情语境），项目详情直接打开；transitioningId 预挂
 *  让随后 Esc/返回的画廊卡片带上锚点（与常规 openDetail 的返回形态一致）。
 *  按稳定 id 解析（同名项目不跳错、改名不失联）；旧档形态（id 缺省）回落
 *  按名——与修复前行为一致 */
function onCliOpenProject(project: { id?: string; name: string }) {
  const target = project.id
    ? projects.snapshots.find((s) => s.config.id === project.id)
    : projects.snapshots.find((s) => s.config.name === project.name)
  if (!target) return
  domain.value = "projects"
  detailTab.value = "info"
  clearSelection()
  focusedId.value = target.config.id
  transitioningId.value = target.config.id
  activeId.value = target.config.id
}

/** 项目详情「本地工具」行 → 工具详情：先收项目详情（activeId 置空让
 *  CliToolsPane 挂载），pane 落 DOM 后直达目标详情（openToolDetailDirect
 *  不走形变——卡片锚点不在场） */
async function onDetailOpenTool(toolKey: string) {
  activeId.value = null
  domain.value = "tools"
  await nextTick()
  cliPaneRef.value?.openToolDetailDirect(toolKey)
}

const filteredSnapshots = computed(() => {
  let list = projects.snapshots
  if (sidebarFilter.value.group === "tag") {
    const tag = sidebarFilter.value.value
    list = list.filter((s) => s.config.tags?.includes(tag))
  } else if (sidebarFilter.value.group === "stack") {
    const stack = sidebarFilter.value.value
    list = list.filter((s) => s.config.stacks?.some((st) => st.name === stack))
  }
  if (errorsOnly.value) list = list.filter((s) => s.state.status === "error")
  const q = search.value.trim().toLowerCase()
  if (!q) return list
  return list.filter(
    (s) =>
      s.config.name.toLowerCase().includes(q) ||
      s.config.command.toLowerCase().includes(q) ||
      s.config.path.toLowerCase().includes(q) ||
      s.config.tags?.some((tag) => tag.toLowerCase().includes(q)),
  )
})

/** 屏幕阅读器播报：筛选/仅看错误变化后报告当前范围与行数 */
const liveAnnouncement = computed(() => {
  const scope = errorsOnly.value
    ? t("list.errorsOnlyHint")
    : sidebarFilter.value.group === "tag"
      ? `#${sidebarFilter.value.value}`
      : sidebarFilter.value.group === "stack"
        ? sidebarFilter.value.value
        : t("title.allProjects")
  return `${scope} · ${filteredSnapshots.value.length}`
})

const activeSnapshot = computed(
  () => projects.snapshots.find((s) => s.config.id === activeId.value) ?? null,
)

/** 侧栏点选：详情态下等价"返回画廊 + 应用筛选"（侧栏是常驻导航） */
function handleSidebarSelect(filter: SidebarFilter) {
  domain.value = "projects"
  sidebarFilter.value = filter
  errorsOnly.value = false
  if (activeId.value) void closeDetail()
}

// View Transitions 编排（对齐原型 v4）：锚点必须在 startViewTransition 之前打到
// 被点击的卡片上——浏览器先截旧快照、后执行回调，旧快照里没有锚点就没有形变起点；
// nextTick 确保锚点类已真实写入 DOM 再启动过渡；动画结束（finished）后清理，
// 否则残留锚点会让下次形变从错误卡片起飞。
async function openDetail(id: string, tab: "info" | "logs" = "info") {
  // 页签归位：新打开的详情默认落信息页（上个项目的日志上下文不带过来）；
  // 右键「日志」可指定直落日志页
  detailTab.value = tab
  // 进入详情即离开列表语境：清空多选；键盘游标留在本次打开的行上——
  // 返回画廊后 Tab 回区，落位/aria-activedescendant 指向用户看过的行
  clearSelection()
  focusedId.value = id
  transitioningId.value = id
  await nextTick()
  await withViewTransition(() => {
    activeId.value = id
  })
  transitioningId.value = null
}

async function closeDetail() {
  const currentId = activeId.value
  if (!currentId) return
  transitioningId.value = currentId
  await nextTick()
  await withViewTransition(() => {
    activeId.value = null
  })
  transitioningId.value = null
}

async function handleSubmit(form: AddProjectForm) {
  const result = validateForm(form)
  if ("error" in result) {
    dialogError.value = t(result.error)
    return
  }
  dialogError.value = null
  dialogSubmitting.value = true
  const verb = editingSnapshot.value ? t("dialog.save") : t("dialog.add")
  try {
    if (editingSnapshot.value) {
      await projects.update({ ...result.input, id: editingSnapshot.value.config.id })
      // 成功不加 toast：对话框关闭 + 卡片变化就是结果；操作历史进系统日志即可
      systemLog(logs, "info", t("app.logUpdated", { name: result.input.name }))
    } else {
      await projects.add(result.input)
      systemLog(logs, "info", t("app.logAdded", { name: result.input.name }))
    }
    showAddDialog.value = false
    editingSnapshot.value = null
    // 成功提交后不再回到子项目选择器；取消/关闭表单才保留（可改选其它子项目）
    subPick.value = null
  } catch (e) {
    // 原始错误保留技术细节，但给非技术用户一句可懂的前缀
    dialogError.value = t("app.actionFailed", { action: verb, error: String(e) })
  } finally {
    dialogSubmitting.value = false
  }
}

/** 编辑对话框统一入口：详情页按钮与卡片右键菜单共用 */
function openEditDialogFor(snapshot: ServiceSnapshot) {
  dialogError.value = null
  editingSnapshot.value = snapshot
  showAddDialog.value = true
}

function openEditDialog() {
  if (!activeSnapshot.value) return
  openEditDialogFor(activeSnapshot.value)
}

// ---------- 多选与键盘导航（Finder 惯例：Cmd/Shift 点选、方向键移动、Enter 打开） ----------
// 多选状态机是纯逻辑，抽在 useGallerySelection 便于单测；行序 = 当前筛选结果

const {
  selectedIds,
  focusedId,
  isSelected,
  clearSelection,
  toggleSelect,
  rangeSelectTo,
  selectAllRows,
  selectSingle,
} = useGallerySelection(() => filteredSnapshots.value.map((s) => s.config.id))

/** 系统原生删除确认（warning Alert；危险语义由确认对话框承载） */
async function confirmDelete(label: string) {
  return ask(t("dialog.deleteAsk", { name: label }), {
    title: t("ctx.delete"),
    kind: "warning",
    okLabel: t("common.delete"),
    cancelLabel: t("common.cancel"),
  })
}

/** 删除选中项（单个或多个），成功后清空选择。
 *  成功反馈就地：行消失即结果（历史进系统日志）；失败保留 toast——
 *  行还在但原因不可见，多选部分失败时的聚合信息有真实价值 */
async function requestDeleteIds(ids: string[]) {
  const names = projects.snapshots
    .filter((s) => ids.includes(s.config.id))
    .map((s) => s.config.name)
  const label = names.length === 1 ? names[0] : t("dialog.deleteAskMulti", { n: names.length })
  if (!(await confirmDelete(label))) return
  for (const id of ids) {
    try {
      await projects.remove(id)
      if (activeId.value === id) closeDetail()
    } catch (e) {
      notify("error", t("app.logRemoveFailed", { error: String(e) }))
    }
  }
  clearSelection()
  systemLog(logs, "info", t("app.logRemoved"))
}

// ---------- 卡片右键菜单（原生上下文菜单：系统渲染与交互） ----------

/** 右键删除确认（区别于详情页删除，作用在列表卡片上） */
/** 原生菜单分组：操作组 / 编辑组 / Delete 单独一组。
 *  危险操作不靠颜色提示，Delete 点击后弹确认对话框 */
async function showProjectContextMenu(snapshot: ServiceSnapshot) {
  // 右键未选中的行：选择重置为该行（Finder 惯例）
  if (!isSelected(snapshot.config.id)) {
    selectSingle(snapshot.config.id)
  }
  // 多选态换一套内容：只留对多个项目都成立的操作；Copy path 合并多行
  if (selectedIds.value.length > 1) {
    const targets = projects.snapshots.filter((s) => selectedIds.value.includes(s.config.id))
    const anyRunning = targets.some(
      (s) => s.state.status === "running" || s.state.status === "starting",
    )
    const anyStopped = targets.some(
      (s) => s.state.status !== "running" && s.state.status !== "starting",
    )
    const items: NativeMenuEntry[] = []
    if (anyStopped) items.push({ type: "item", id: "start", label: t("common.start") })
    if (anyRunning) items.push({ type: "item", id: "stop", label: t("common.stop") })
    items.push(
      { type: "separator" },
      { type: "item", id: "delete", label: t("ctx.delete") },
      { type: "separator" },
      { type: "item", id: "copy", label: t("ctx.copyPath") },
    )
    await popupNativeMenu(items, (key) => void handleCtxSelect(key, snapshot))
    return
  }
  const running = snapshot.state.status === "running" || snapshot.state.status === "starting"
  const item = (id: string, label: string, disabled = false): NativeMenuEntry => ({
    type: "item",
    id,
    label,
    disabled,
  })
  await popupNativeMenu(
    [
      running ? item("stop", t("common.stop")) : item("start", t("common.start")),
      item("restart", t("common.restart")),
      item("open", t("ctx.openUrl"), !snapshot.config.url),
      item("logs", t("ctx.logs")),
      item("terminal", t("common.openInTerminal")),
      { type: "separator" },
      item("edit", t("ctx.edit")),
      item("copy", t("ctx.copyPath")),
      { type: "separator" },
      item("delete", t("ctx.delete")),
    ],
    (key) => void handleCtxSelect(key, snapshot),
  )
}

const ctxActionLabels: Record<string, () => string> = {
  start: () => t("common.start"),
  stop: () => t("common.stop"),
  restart: () => t("common.restart"),
  open: () => t("ctx.openUrl"),
  terminal: () => t("common.openInTerminal"),
  copy: () => t("ctx.copyPath"),
}

async function handleCtxSelect(key: string, s: ServiceSnapshot) {
  // 多选态：start/stop/delete 作用于全部选中项，copy 合并多行路径
  const ids = selectedIds.value.includes(s.config.id) ? selectedIds.value : [s.config.id]
  const id = s.config.id
  try {
    switch (key) {
      case "start":
        for (const pid of ids) await serviceActions.start(pid)
        break
      case "stop":
        for (const pid of ids) await serviceActions.stop(pid)
        break
      case "restart":
        await serviceActions.restart(id)
        break
      case "open":
        if (s.config.url) await openExternal(s.config.url)
        break
      case "logs":
        openDetail(id, "logs")
        break
      case "terminal":
        await api.terminalOpen(s.config.path)
        break
      case "edit":
        openEditDialogFor(s)
        break
      case "copy":
        // 菜单点击本身就是确认动作：静默复制，原生应用惯例不给反馈；
        // 多选时按选中顺序换行合并（Finder 对多文件复制路径的标准行为）
        await writeText(
          projects.snapshots
            .filter((x) => ids.includes(x.config.id))
            .map((x) => x.config.path)
            .join("\n"),
        )
        break
      case "delete":
        await requestDeleteIds(ids)
        break
    }
  } catch (e) {
    // 启停/打开失败：卡片自身状态（error 态 + 归因）就是就地反馈，只留项目日志；
    // 复制路径失败：菜单已关且无表面，toast 是唯一可见通道
    logs.push(id, "error", String(e))
    if (key === "copy" || key === "terminal") {
      toasts.push(
        t("app.actionFailed", { action: ctxActionLabels[key]?.() ?? key, error: String(e) }),
        "error",
      )
    }
  }
}

// ---------- 拖拽 / 启动 / 批量 ----------

/** 画廊视图形态（卡片/列表）：偏好持久化，默认卡片（macOS 惯例收进「更多」菜单切换） */
const viewForm = ref<"card" | "list">(
  (() => {
    try {
      return localStorage.getItem("noterm.viewForm") === "list" ? "list" : "card"
    } catch {
      return "card"
    }
  })(),
)

function setViewForm(form: "card" | "list") {
  viewForm.value = form
  try {
    localStorage.setItem("noterm.viewForm", form)
  } catch {
    /* 存储不可用 */
  }
}

/** 详情页签（信息/日志）：状态归 App——TitleBar 页签条与详情页共用 */
const detailTab = ref<"info" | "logs">("info")

/** 页头动作行的启停/重启（v6 自 TitleBar 迁入 ServiceDetail，经事件回到此处
 *  统一执行）：失败走项目日志——详情页的状态徽章 + 错误行（人话归因）就是
 *  就地反馈，与卡片/列表行内按钮同款口径 */
async function runDetailAction(kind: "start" | "stop" | "restart") {
  const snapshot = activeSnapshot.value
  if (!snapshot) return
  const id = snapshot.config.id
  const label = t(
    kind === "start" ? "common.start" : kind === "stop" ? "common.stop" : "common.restart",
  )
  try {
    if (kind === "start") await serviceActions.start(id)
    else if (kind === "stop") await serviceActions.stop(id)
    else await serviceActions.restart(id)
  } catch (e) {
    logs.push(id, "error", t("app.actionFailed", { action: label, error: String(e) }))
  }
}

/** 项目详情 ⋯：在默认终端中打开项目工作目录（TitleBar 菜单入口） */
async function openDetailTerminal() {
  const snapshot = activeSnapshot.value
  const path = snapshot?.config.path
  if (!path) return
  try {
    await api.terminalOpen(path)
  } catch (e) {
    toasts.push(String(e), "error")
  }
}

/** 项目详情「在 Finder 中显示」（2026-09-29 频率归位对调：自 TitleBar ⋯ 菜单
 *  迁入页头动作行；失败归因走项目日志——Finder 弹出即成功反馈，不出 toast） */
async function revealDetail() {
  const snapshot = activeSnapshot.value
  const path = snapshot?.config.path
  if (!path || !snapshot) return
  try {
    await revealInFinder(path)
  } catch (e) {
    logs.push(snapshot.config.id, "error", t("detail.logOpenDirFailed", { error: String(e) }))
  }
}

/** 详情页删除：系统原生确认（warning），确认后移除。
 *  成功就地（详情关闭即结果，历史进系统日志）；失败保留 toast 同列表删除 */
async function requestDeleteDetail() {
  const snapshot = activeSnapshot.value
  if (!snapshot) return
  if (await confirmDelete(snapshot.config.name)) {
    try {
      await projects.remove(snapshot.config.id)
      closeDetail()
      systemLog(logs, "info", t("app.logRemoved"))
    } catch (e) {
      notify("error", t("app.logRemoveFailed", { error: String(e) }))
    }
  }
}

onMounted(async () => {
  initI18n()
  await Promise.all([projects.init(), logs.init(), clitools.init()])
  // 启动回填：把各项目持久化的历史日志拉进内存（引擎已从日志文件加载进环）
  await logs.loadRecent(projects.snapshots.map((s) => s.config.id))
  // 拦截 WebView 默认右键菜单（dev 下是浏览器菜单）：有自定义处理器的元素
  // 自己 .prevent 了，这里兜住其余空白区域；输入类放行（保留系统复制/粘贴菜单）
  document.addEventListener("contextmenu", (e) => {
    const el = e.target as HTMLElement | null
    if (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable)) return
    e.preventDefault()
  })
  // 点击空白处清除多选：只有内容区（画廊）的空白清除；侧栏/工具栏/状态栏
  // 等界面骨架与卡片/按钮/弹窗内部不触发——骨架区域保留选中并转灰显示
  // （与点侧栏同款语义；此前工具栏空白走清除，与侧栏行为不一致）
  document.addEventListener("click", (e) => {
    // 按压周期随 click 收尾：解除防闪置灰（与下方清除同帧生效，无中间帧）
    pressSuppress.value = false
    if (activeSnapshot.value || selectedIds.value.length === 0) return
    if (e.metaKey || e.ctrlKey || e.shiftKey) return
    const el = e.target as HTMLElement | null
    if (!el) return
    if (el.closest("[data-row-id]")) return
    if (
      el.closest(
        "aside, header, footer, dialog, .modal-panel, .float-panel, button, a, input, textarea, label",
      )
    )
      return
    clearSelection()
    // 焦点不在此收尾：空白 mousedown 未阻默认，按压时焦点已自然落进画廊
    // 容器（最近可聚焦祖先）——曾在此把区域外焦点 blur 掉，焦点跌回 body
    // 造成区域键盘死键（⌘A 被原生菜单吃掉），2026-09-18 踩过
  })
  // 区域激活态：最近一次交互落点说了算（信号量 galleryFocused，写点仅
  // 三处——这里的按压落点、focusin 落点、画廊 keydown 到达，见其声明处
  // 注释）。不能用 focus-within ∥ 按压落点的纯派生：WebKit 点击非聚焦
  // 骨架（工具栏空白）可能不移走焦点，焦点信号滞留真值，"或"出来会把
  // 点工具栏误判为仍在区域内（2026-09-18 实测）
  document.addEventListener("pointerdown", (e) => {
    const el = e.target as HTMLElement | null
    const inRegion = !!el?.closest("[data-gallery-region]")
    galleryFocused.value = inRegion
    if (inRegion) {
      // 任意区内按压（含行内/空白/右键）先记来源：随后浏览器把焦点聚到
      // 容器时，focusin 据此跳过"首项落位"（防按下瞬间首卡闪现选中态）。
      // 旗标由 window pointerup 兜底复位
      mousePressInRegion = true
    }
    // 防闪烁：带选中按压空白（取消选中的按压）期间，选中保持灰、松手由
    // 上面 click 监听清除。用状态类而非 mousedown 阻默认——阻默认会连
    // WKWebView"点击恢复键盘响应"一起取消，窗口重激活后点空白会让区域
    // 键盘全灭（2026-09-18 踩过）。仅左键：右键菜单期间选中应保持原色
    pressSuppress.value =
      e.button === 0 && inRegion && isBlankArea(el) && selectedIds.value.length > 0
    // 透明窗口"点击不激活"兜底：首击若原生窗口未聚焦（方向键仍打到别的
    // 应用），主动激活。前提是 tauri.conf 的 acceptFirstMouse——首击被
    // 投递进 webview，这里才有机会跑；正常激活路径生效时 setFocus 等价
    // 空操作
    if (!windowFocused.value) void getCurrentWindow().setFocus()
  })
  // 系统菜单栏自定义项：Rust menu_event → 前端分发
  unlistenMenu = await listen<string>("menu-action", (e) => {
    switch (e.payload) {
      case "open-settings":
        settingsOpen.value = true
        break
      case "toggle-sidebar":
        toggleSidebar()
        break
      case "view-gallery":
        setViewForm("card")
        break
      case "view-list":
        setViewForm("list")
        break
    }
  })
  // 跟随系统辅助功能「降低透明度」：挂类把半透明背景/模糊降级为实色，
  // 原生侧同时摘除 vibrancy（见 lib.rs 轮询任务）。先查初始值再订阅变化，
  // 翻转窗口期内的一次事件重复 toggle 幂等无害
  try {
    document.documentElement.classList.toggle("reduce-transparency", await api.reduceTransparency())
  } catch {
    /* 非 Tauri 环境（单测/浏览器直开） */
  }
  unlistenReduce = await listen<boolean>("reduce-transparency", (e) => {
    document.documentElement.classList.toggle("reduce-transparency", e.payload)
  })
  // 窗口焦点态：选中行高亮在失焦时转灰（Finder/Mail 惯例）。
  // 再激活时做 DOM 焦点恢复：WKWebView 在窗口失活时会把 DOM 焦点丢回
  // body，重新激活后若焦点停在 body，⌘A 等键会被原生菜单的 Select All
  // 吃掉、区域键盘全部失灵，只有 Tab 能救——恢复失焦前的焦点持有者
  // （Finder 的 first responder 语义）。持有者经 focusin 持续追踪：
  // 失焦事件到达 JS 时焦点可能已被丢回 body，靠 blur 瞬间捕获会扑空
  document.addEventListener("focusin", trackLastFocus)
  unlistenFocus = await getCurrentWindow().onFocusChanged(
    ({ payload: focused }: { payload: boolean }) => {
      windowFocused.value = focused
      if (focused) restoreRegionFocus()
    },
  )
  // 强调色跟随系统（第一版：启动读取一次）；派生浅色底供选中行使用
  const accent = await api.readAccentColor().catch(() => null)
  if (accent) document.documentElement.style.setProperty("--nt-accent", accent)
  // 引擎自检：验证 noterm-engine（Rust）→ Tauri command → 前端全链路
  try {
    const info = await api.engineInfo()
    systemLog(logs, "info", info)
  } catch (e) {
    systemLog(logs, "error", t("app.logEngineCheckFailed", { error: String(e) }))
  }
  // 拖拽文件夹 → 添加项目（详情态同样响应：预填对话框直接盖在详情上，不再静默忽略）
  unlistenDrag = await getCurrentWebview().onDragDropEvent(async (event) => {
    if (event.payload.type === "enter" || event.payload.type === "over") {
      dragOver.value = true
      return
    }
    dragOver.value = false
    if (event.payload.type !== "drop") return
    const paths = event.payload.paths
    if (paths.length === 0) return
    if (paths.length > 1) {
      notify("error", t("app.logDropMultiple"))
      return
    }
    const folder = paths[0]
    if (!(await api.pathIsDir(folder).catch(() => false))) {
      notify("error", t("app.logDropNotDir"))
      return
    }
    await prefillFromFolder(folder)
  })
  document.addEventListener("keydown", onGlobalKeydown)
  // 按压收尾兜底：pointerup 复位来源旗标（按压落在区域内但 focusin 未
  // 触发、或拖出区域才松手时，不能让下一次 Tab 进区被误判为鼠标）；
  // pointercancel 不产生 click，防闪置灰须在此显式解除（pointerup 不动它
  // ——它与 click 之间若插入渲染帧，选中会闪一帧强调色）
  window.addEventListener("pointerup", resetMousePressFlag)
  window.addEventListener("pointercancel", cancelPressState)
})

function resetMousePressFlag() {
  mousePressInRegion = false
}

/** 按压被系统打断（无 click 跟随）：按压期状态全部复位 */
function cancelPressState() {
  mousePressInRegion = false
  pressSuppress.value = false
}

onBeforeUnmount(() => {
  unlistenDrag?.()
  unlistenMenu?.()
  unlistenFocus?.()
  unlistenReduce?.()
  document.removeEventListener("keydown", onGlobalKeydown)
  document.removeEventListener("focusin", trackLastFocus)
  window.removeEventListener("pointerup", resetMousePressFlag)
  window.removeEventListener("pointercancel", cancelPressState)
})

function openAddDialog(template?: string) {
  dialogError.value = null
  editingSnapshot.value = null
  commandSource.value = null
  dialogTemplate.value = template
    ? { id: "", name: "", note: "", path: "", command: template, env: {} }
    : null
  showAddDialog.value = true
}

/** "打开已有项目"：直达系统目录选择器；取消则无事发生，选定后预填并回创建表单 */
async function openExistingFolder() {
  const selected = await open({ directory: true, multiple: false, title: t("dialog.pickDir") })
  if (typeof selected !== "string") return
  await prefillFromFolder(selected)
}

/** 选定项目文件夹后的公共预填管线：识别启动命令 → 预填路径与项目名 → 回创建表单。
 *  根目录识别不到时下探一层列举子项目候选，交由用户在表单里点选导入 */
async function prefillFromFolder(folder: string) {
  const detected = await api.detectProjectCommand(folder).catch(() => null)
  dialogError.value = null
  editingSnapshot.value = null

  // 根目录不可运行时先弹子项目选择器（只列出，不替用户决定）；
  // 选定后以子项目的路径/命令/来源预填创建表单
  if (!detected) {
    const children = await api.detectSubprojects(folder).catch(() => [])
    if (children.length > 0) {
      subPick.value = {
        baseDir: folder,
        candidates: children.map((c) => ({
          path: `${folder}/${c.dir}`,
          name: c.dir,
          command: c.command,
          source: c.source,
          note: c.note ?? "",
        })),
      }
      return
    }
  }

  dialogTemplate.value = {
    id: "",
    name: folder.split("/").filter(Boolean).pop() ?? "",
    note: "",
    path: folder,
    command: detected?.command ?? "",
    env: {},
  }
  commandSource.value = detected?.source ?? null
  showAddDialog.value = true
}

/** 选择器选定子项目：以子项目身份打开创建表单 */
function importSubproject(sp: SubprojectCandidate) {
  dialogError.value = null
  editingSnapshot.value = null
  dialogTemplate.value = {
    id: "",
    name: sp.name,
    note: sp.note,
    path: sp.path,
    command: sp.command,
    env: {},
  }
  commandSource.value = sp.source
  showAddDialog.value = true
}

// 拖拽识别（P1）：拖入单个项目文件夹走与"打开已有"相同的预填管线
const dragOver = ref(false)
let unlistenDrag: (() => void) | null = null
let unlistenMenu: (() => void) | null = null
let unlistenFocus: (() => void) | null = null
let unlistenReduce: (() => void) | null = null
/** 最后一个有效 DOM 焦点持有者（不含 body；再激活时恢复，见 onFocusChanged 注释） */
let focusBeforeBlur: HTMLElement | null = null

/** DOM 焦点全程追踪，喂两个消费方：
 *  - 区域内与否 → galleryFocused 的焦点信号（Tab 进出区、程序聚焦、
 *    窗口失活丢回 body 都经此反映）
 *  - 非 body 持有者记录在案，供窗口再激活时恢复 first responder */
function trackLastFocus(e: FocusEvent) {
  const el = e.target
  if (!(el instanceof HTMLElement)) return
  galleryFocused.value = !!el.closest("[data-gallery-region]")
  if (el !== document.body) focusBeforeBlur = el
}

/** 窗口再激活的 DOM 焦点恢复：webview 自己保住了焦点就不动（activeElement
 *  非 body）；否则优先回到失焦前的持有者（已随区域重挂载而断链时）回落到
 *  画廊容器——区域键盘（方向键/⌘A/Space）都以"焦点在区域内"为前提。
 *  兜底只在画廊可见且无弹层时生效：弹层有自己的焦点陷阱，详情态无容器可落 */
function restoreRegionFocus() {
  const active = document.activeElement
  if (active && active !== document.body) return
  if (focusBeforeBlur?.isConnected) {
    focusBeforeBlur.focus()
    return
  }
  if (
    activeSnapshot.value ||
    showAddDialog.value ||
    settingsOpen.value ||
    subPick.value !== null ||
    stopAllPending.value
  )
    return
  // 两域的区域容器互斥挂载（画廊 / 工具清单），选中其一即当前域的键盘落点
  document.querySelector<HTMLElement>("[data-gallery-region], [data-tools-region]")?.focus()
}

function closeDialog() {
  showAddDialog.value = false
  editingSnapshot.value = null
  dialogTemplate.value = null
  commandSource.value = null
  // subPick 保留：表单来自选择器时，关闭即回到选择器重新挑选
}

/** 批量执行中（标题栏 spinner） */
const batching = ref(false)

/** 批量执行进度：标题栏逐项播报"正在启动 2/5" */
const batchProgress = ref<{ done: number; total: number; verb: "start" | "stop" } | null>(null)

/** 批量执行结果弹确认（有运行中即全部停止先经 ConfirmDialog 列出名单） */
const stopAllPending = ref(false)

async function requestStopAll() {
  if (projects.runningCount === 0) {
    toasts.push(t("app.noneRunning"))
    return
  }
  // 只要还有运行中的项目就点名确认——同一危险操作不做两种礼貌
  stopAllPending.value = true
}

function confirmStopAll() {
  stopAllPending.value = false
  void batchAction("stop")
}

const stopAllNames = computed(() =>
  projects.snapshots
    .filter((s) => s.state.status === "running" || s.state.status === "starting")
    .map((s) => s.config.name)
    .join("、"),
)

/** 批量启动/停止（P1）：逐个执行，已处于目标态的项目自动跳过 */
async function batchAction(kind: "start" | "stop") {
  if (batching.value) return
  const targets = projects.snapshots.filter((s) =>
    kind === "start"
      ? s.state.status === "stopped" || s.state.status === "error"
      : s.state.status === "running" || s.state.status === "starting",
  )
  if (targets.length === 0) {
    toasts.push(t(kind === "start" ? "app.allRunning" : "app.noneRunning"))
    return
  }
  batching.value = true
  batchProgress.value = { done: 0, total: targets.length, verb: kind }
  let ok = 0
  try {
    for (const [i, s] of targets.entries()) {
      try {
        if (kind === "start") await serviceActions.start(s.config.id)
        else await serviceActions.stop(s.config.id)
        ok++
      } catch {
        /* 单个失败不中断整批 */
      }
      if (batchProgress.value) batchProgress.value.done = i + 1
    }
  } finally {
    batching.value = false
    batchProgress.value = null
  }
  const verb = kind === "start" ? t("common.start") : t("common.stop")
  notify(
    ok === targets.length ? "info" : "error",
    t("app.batchDone", { action: verb, ok, total: targets.length }),
  )
}

// ---------- 全局键盘快捷键（⌘F 聚焦搜索 / ⌘N 新建 / ⌘P⌘T 切域） ----------

/** Tab 停靠点（区域模型）：搜索框 → 侧栏 → 卡片区。
 *  隐藏态侧栏有 inert 兜底；详情态搜索框不渲染，停靠点自动收敛；
 *  工具域的区域容器（data-tools-region）与画廊互斥挂载，同为一个停靠点 */
function regionStops(): HTMLElement[] {
  const stops: HTMLElement[] = []
  const search = document.querySelector<HTMLElement>("[data-search-input]")
  const nav = document.querySelector<HTMLElement>("aside nav")
  const gallery = document.querySelector<HTMLElement>("[data-gallery-region], [data-tools-region]")
  if (search) stops.push(search)
  if (nav && !nav.closest("aside")?.inert) stops.push(nav)
  if (gallery) stops.push(gallery)
  return stops
}

// 结构类型引用而非 InstanceType<typeof TitleBar>：TitleBar 在 script 里只出现在
// 类型位会被 Biome 误判为"type-only import"建议改成 import type，从而破坏模板解析
const titleBarRef = ref<{ focusSearch: () => void } | null>(null)
const detailRef = ref<{ focusLogSearch: () => void } | null>(null)

function onGlobalKeydown(e: KeyboardEvent) {
  // Esc 从详情返回画廊（弹层/菜单各自的 Esc 处理优先，仅在全空时接管）
  if (e.key === "Escape") {
    const anyOverlay =
      showAddDialog.value || settingsOpen.value || subPick.value !== null || stopAllPending.value
    if (!anyOverlay && activeSnapshot.value) {
      e.preventDefault()
      void closeDetail()
    }
    return
  }
  if (!(e.metaKey || e.ctrlKey) && e.key === "Tab" && !e.altKey && !e.defaultPrevented) {
    // WebKit 页内 Tab 不回绕：末位点再 Tab 会把焦点送出 WebView（表现为
    // 焦点凭空丢失，三个区域都无状态）；首位点 Shift+Tab 对称——手动送回另一端
    const stops = regionStops()
    if (stops.length > 0) {
      const active = document.activeElement
      if (!e.shiftKey && stops[stops.length - 1].contains(active)) {
        e.preventDefault()
        stops[0].focus()
      } else if (e.shiftKey && stops[0].contains(active)) {
        e.preventDefault()
        stops[stops.length - 1].focus()
      }
    }
    return
  }
  if (!(e.metaKey || e.ctrlKey)) return
  const key = e.key.toLowerCase()
  if (key === "f") {
    e.preventDefault()
    // 搜索跟人走：详情态最高频是搜日志，画廊态是搜项目
    if (activeSnapshot.value) detailRef.value?.focusLogSearch()
    else titleBarRef.value?.focusSearch()
  } else if (key === "n" && !showAddDialog.value && !settingsOpen.value) {
    e.preventDefault()
    openAddDialog()
  } else if (key === "o" && !showAddDialog.value && !settingsOpen.value) {
    // ⌘O 打开已有项目（与 ＋ 菜单同管线：系统目录选择器 → 自动识别 → 预填表单）
    e.preventDefault()
    void openExistingFolder()
  } else if (
    (key === "p" || key === "t") &&
    !e.altKey &&
    !e.shiftKey &&
    !showAddDialog.value &&
    !settingsOpen.value
  ) {
    // ⌘P/⌘T 域切换（分段控制的快捷键镜像；工具栏两段的 :title 同步标注）。
    // WKWebView 里 ⌘P 打印/⌘T 新标签不适用但必须防默认（否则进系统打印
    // 面板）。与既有快捷键无冲突（前端 ⌘F/⌘N/⌘O，原生菜单 ⌘,/⌃⌘S/⌘1/⌘2）；
    // 修饰键限定不带 ⌥/⇧（留给将来的变体）；弹层开着不切（⌘N/⌘O 同款
    // 守卫——设置/新建面板开着在背后切域是视觉怪异）。详情态按下走
    // onSwitchDomain 既有收详情语义（详情态全屏，两域内容不能叠）
    e.preventDefault()
    onSwitchDomain(key === "p" ? "projects" : "tools")
  }
}
/** 列表区键盘（备忘录式区域模型）：容器持有 tabindex，
 *  方向键/⌘A/Enter/Delete 只在焦点位于列表区时生效；搜索框编辑文本不受扰 */
function onGalleryKeydown(e: KeyboardEvent) {
  // 键盘到达容器 = 区域持有键盘语境（WebKit 点非聚焦骨架可能不移走焦点，
  // 按压落点信号已在区外、按键却仍落在容器——此时置真才与实际一致）
  galleryFocused.value = true
  const ids = filteredSnapshots.value.map((s) => s.config.id)
  if (ids.length === 0) return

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
    if (viewForm.value === "card") {
      const grid = document.querySelector("[data-gallery-grid]")
      cols = Math.max(
        1,
        grid ? getComputedStyle(grid).gridTemplateColumns.split(" ").filter(Boolean).length : 3,
      )
    }
    if (viewForm.value === "list" && (e.key === "ArrowLeft" || e.key === "ArrowRight")) return
    const cur = ids.indexOf(focusedId.value ?? selectedIds.value.at(-1) ?? "")
    let next = cur < 0 ? 0 : cur
    if (e.key === "ArrowRight") next = Math.min(cur + 1, ids.length - 1)
    if (e.key === "ArrowLeft") next = Math.max(cur - 1, 0)
    if (e.key === "ArrowDown") next = Math.min(cur + cols, ids.length - 1)
    if (e.key === "ArrowUp") next = Math.max(cur - cols, 0)
    const id = ids[next]
    selectSingle(id)
    document.querySelector(`[data-row-id="${id}"]`)?.scrollIntoView({ block: "nearest" })
    return
  }
  if (e.key === "Enter") {
    const id = focusedId.value
    if (id && ids.includes(id)) {
      e.preventDefault()
      void openDetail(id)
    }
    return
  }
  if (e.key === " ") {
    // 空格：对选中行批量启停（有运行中→停掉它们；否则全部启动）——
    // 行内按钮 tabindex=-1 不可 Tab，Space 是纯键盘的启停直达路径
    const targets = selectedIds.value.length
      ? selectedIds.value
      : focusedId.value
        ? [focusedId.value]
        : []
    if (targets.length === 0) return
    e.preventDefault()
    const snaps = projects.snapshots.filter((s) => targets.includes(s.config.id))
    const anyRunning = snaps.some(
      (s) => s.state.status === "running" || s.state.status === "starting",
    )
    void (async () => {
      try {
        for (const s of snaps) {
          const alive = s.state.status === "running" || s.state.status === "starting"
          if (anyRunning && alive) await serviceActions.stop(s.config.id)
          else if (!anyRunning) await serviceActions.start(s.config.id)
        }
      } catch (err) {
        notify(
          "error",
          t("app.actionFailed", {
            action: anyRunning ? t("common.stop") : t("common.start"),
            error: String(err),
          }),
        )
      }
    })()
    return
  }
  if (e.key === "Delete" || e.key === "Backspace") {
    const targets = selectedIds.value.length
      ? selectedIds.value
      : focusedId.value
        ? [focusedId.value]
        : []
    if (targets.length) {
      e.preventDefault()
      void requestDeleteIds(targets)
    }
  }
}

/** 鼠标按压期间进入的容器焦点不做"首项落位"：点击行会先让容器拿到焦点，
 *  若在此处自动选中（为键盘 Tab 准备的落位逻辑），按下瞬间首卡/首行会闪现
 *  选中态——点非首项进详情再返回后尤其明显（选择被清空，落位逻辑重新生效） */
let mousePressInRegion = false

/** 列表区获得焦点的落点（区域模型）：
 *  - 焦点落在某行内部（点击卡片上的按钮）：选中该行
 *  - 鼠标按压产生的容器焦点：只恢复区域激活态，不动选择（选中交给随后的
 *    click 语义：普通点击进详情 / 修饰键点选）
 *  - Tab 进区（容器自身）：无选中时落到方向键游标残留位置，否则第一项 */
function onGalleryFocusin(e: FocusEvent) {
  const row = (e.target as HTMLElement | null)?.closest("[data-row-id]")
  if (row instanceof HTMLElement) {
    const id = row.dataset.rowId
    if (id && !isSelected(id)) {
      selectSingle(id)
    }
    return
  }
  if (mousePressInRegion) {
    mousePressInRegion = false // 消费掉：本次容器焦点由鼠标按压带出
    return
  }
  if (selectedIds.value.length > 0) return
  const ids = filteredSnapshots.value.map((s) => s.config.id)
  const id = focusedId.value && ids.includes(focusedId.value) ? focusedId.value : ids[0]
  if (id) {
    selectSingle(id)
  }
}

/** 卡片区是否为活动区域（Finder 惯例——选中高亮的强调色只在列表持有
 *  语境时保留；选中本身不丢，回区即恢复）。单一信号量："最近一次交互
 *  落点"说了算，写点只有三处事实信号——pointerdown 落点、focusin 落点
 *  （Tab / 程序聚焦 / 窗口失活丢回 body 都走它）、画廊 keydown 到达
 *  （键盘落在容器 = 区域持有键盘语境；WebKit 点击非聚焦骨架可能不移走
 *  焦点，此后按键仍落在容器，置真才诚实）。窗口级失焦另由
 *  app-window-blurred 置灰兜底。禁止加第四个写点或例外分支——多写点
 *  互相修补是遗留 bug 的老路（2026-09-18 教训，详见 AGENTS.md 已知坑） */
const galleryFocused = ref(true)

/** 带选中按压画廊空白：按压期间选中保持灰、松手清除。由 pointerdown 置位、
 *  click/pointercancel 复位（CSS 规则 .is-pressing，同 gallery-unfocused），
 *  取代旧的 mousedown 阻默认方案 */
const pressSuppress = ref(false)

/** WKWebView 点击行/卡片（非按钮——按钮已 .stop）后焦点可能留在 body，
 *  方向键事件就到不了容器 keydown：拉回容器，保证随后的按键可用。
 *  只对行内点击生效——空白点击不聚（focusin 兜底会选中首卡，违背
 *  "点空白取消选中"），清除交给 document 的 click 监听 */
function onGalleryClick(e: MouseEvent) {
  const el = e.target as HTMLElement | null
  if (!el?.closest("[data-row-id]")) return
  const region = e.currentTarget as HTMLElement
  if (!region.contains(document.activeElement)) region.focus()
}

/** 按压目标是否为空白区（非行/按钮/输入等交互元素） */
function isBlankArea(el: HTMLElement | null): boolean {
  return !el?.closest("[data-row-id], button, a, input, textarea, label")
}
</script>

<template>
  <!-- v5 原生结构（project-list.html）：全宽 52px 工具条（红绿灯+收合在左，
       动作/搜索在右）→ 平铺侧栏（bg-sidebar + 右 hairline，无浮岛）+ 内容区平铺
       → 底部状态栏全宽贴底 -->
  <div class="flex h-full w-full flex-col bg-app-bg" :class="{ 'app-window-blurred': !windowFocused }">
    <TitleBar
      ref="titleBarRef"
      v-model:search="search"
      :detail-title="activeSnapshot?.config.name ?? cliDetail?.name ?? null"
      :detail-status="activeSnapshot?.state.status ?? null"
      :has-projects="projects.snapshots.length > 0"
      :all-running="allRunning"
      :view-form="viewForm"
      :batching="batching"
      :batch-progress="batchProgress"
      :context-domain="domain"
      :cli-checking="clitools.checking"
      :cli-detail="cliDetail"
      @toggle-sidebar="toggleSidebar"
      @check-cli-updates="onCheckCliUpdates"
      @rescan-cli="clitools.rescan()"
      @switch-domain="onSwitchDomain"
      @cli-detail-action="onCliDetailAction"
      @back="activeSnapshot ? closeDetail() : cliPaneRef?.closeDetail()"
      @create-blank="openAddDialog()"
      @create-open="openExistingFolder"
      @edit="openEditDialog"
      @start-all="batchAction('start')"
      @stop-all="requestStopAll"
      @open-settings="settingsOpen = true"
      @set-view-form="setViewForm"
      @open-detail-terminal="openDetailTerminal"
      @delete-detail="requestDeleteDetail"
    />

    <div class="flex min-h-0 min-w-0 flex-1">
      <!-- 平铺侧栏：贴窗口左缘/工具条底/状态栏顶，收起时宽度归零；
           详情态全屏覆盖侧栏（返回画廊时还原）；右缘手柄可拖宽（240~320）。
           inert：收起/详情态下容器仍有 w-0 残留 DOM，不加会把 Tab 停靠点
           留在不可见的导航上（幽灵焦点） -->
      <aside
        :inert="!sidebarVisible"
        class="relative min-h-0 shrink-0 overflow-hidden border-r-[0.5px] bg-sidebar-bg"
        :class="[
          sidebarVisible ? 'border-hairline' : 'w-0 border-transparent',
          sidebarResizing
            ? ''
            : 'transition-[width] duration-200 ease-[cubic-bezier(0.2,0.8,0.2,1)]',
        ]"
        :style="sidebarVisible ? { width: `${sidebarWidth}px` } : undefined"
      >
        <ProjectSidebar
          :active-domain="domain"
          :total-count="projects.snapshots.length"
          :tags="tagCounts"
          :stacks="stackCounts"
          :filter="sidebarFilter"
          :window-focused="windowFocused"
          :tools-count="clitools.tools.length"
          :tools-updatable="clitools.updatableCount"
          :tools-agents-count="clitools.agents.length"
          :tools-sources="cliSourceGroups"
          :tools-filter="domain === 'tools' ? toolsFilter : undefined"
          @select="handleSidebarSelect"
          @select-tools="handleSidebarToolsSelect"
        />
        <!-- 拖宽手柄：右缘 6px 热区，hover/拖拽显示 accent 线，双击复位 -->
        <div
          v-if="sidebarVisible"
          class="absolute inset-y-0 right-0 z-10 flex w-1.5 cursor-col-resize touch-none justify-center"
          :title="t('sidebar.resize')"
          @pointerdown="onSidebarDragStart"
          @dblclick="resetSidebarWidth"
        >
          <span
            class="h-full w-px transition-colors"
            :class="sidebarResizing ? 'bg-accent' : 'hover:bg-accent'"
          />
        </div>
      </aside>

      <!-- 内容列：平铺在窗口底色上 -->
      <div class="flex min-h-0 min-w-0 flex-1 flex-col">
        <main class="flex min-h-0 flex-1">
          <!-- 左侧：画廊 / 工具清单 / 详情（项目与工具平级两域，侧栏承载身份） -->
          <template v-if="!activeSnapshot && domain === 'projects'">
            <div class="flex min-h-0 min-w-0 flex-1 flex-col">
              <!-- 空状态：还没有任何项目 -->
              <div
                v-if="projects.snapshots.length === 0 && projects.loaded"
                class="flex flex-1 items-center justify-center p-8"
              >
                <div class="flex max-w-sm flex-col items-center text-center">
                  <div
                    class="mb-5 flex h-14 w-14 items-center justify-center rounded-[10px] bg-fill-active text-ink-muted"
                  >
                    <Rocket class="h-7 w-7" :stroke-width="1.5" />
                  </div>
                  <div class="mb-1.5 text-[15px] font-semibold text-ink">
                    {{ t("app.emptyTitle") }}
                  </div>
                  <p class="mb-6 text-[12px] leading-relaxed text-ink-secondary">
                    {{ t("app.emptyDesc") }}
                  </p>
                  <button type="button" class="btn-primary h-9 px-5" @click="openAddDialog()">
                    {{ t("app.addProject") }}
                  </button>
                  <div class="mt-5 flex flex-wrap items-center justify-center gap-1.5">
                    <span class="text-[11px] text-ink-muted">{{ t("app.templates") }}</span>
                    <button
                      v-for="tpl in TEMPLATE_COMMANDS"
                      :key="tpl"
                      type="button"
                      class="focus-ring rounded-[6px] border-[0.5px] border-hairline bg-fill-active px-2 py-1 font-mono text-[11px] text-ink-secondary transition-colors hover:bg-fill-hover hover:text-ink"
                      @click="openAddDialog(tpl)"
                    >
                      {{ tpl }}
                    </button>
                  </div>
                  <!-- 品牌画布：空态是 slogan 唯一的常驻位 -->
                  <div class="mt-7 text-[11px] font-medium tracking-wide text-ink-muted">
                    {{ t("app.slogan") }}
                  </div>
                </div>
              </div>

              <!-- 有项目但搜索无结果：给一键清除出口，不留死胡同 -->
              <div v-else-if="filteredSnapshots.length === 0" class="flex flex-1 items-center justify-center p-8">
                <div class="flex flex-col items-center gap-3">
                  <div class="text-[13px] text-ink-secondary">{{ t("app.noMatch", { query: search }) }}</div>
                  <button type="button" class="btn-secondary" @click="search = ''">
                    {{ t("app.clearSearch") }}
                  </button>
                </div>
              </div>

              <!-- 项目卡片瀑布流：列数跟随容器宽度自适应（日志面板开合自动增减列）；
                   上下渐隐遮罩补偿隐藏滚动条、提示可滚动 -->
              <!-- 画廊包装层必须 min-h-0：作为 column flex 的 item，默认
                   min-height:auto 会拒绝收缩到内容以下，把滚动容器撑到内容
                   高度、高度约束链断裂——卡片被裁掉且整页无处可滚 -->
              <div
              v-else
              tabindex="0"
              data-gallery-region
              class="flex min-h-0 min-w-0 flex-1 flex-col focus:outline-none"
              :class="{ 'gallery-unfocused': !galleryFocused, 'is-pressing': pressSuppress }"
              @keydown="onGalleryKeydown"
              @focusin="onGalleryFocusin"
              @click="onGalleryClick"
            >
                <!-- 卡片形态：3 列小块为基准，随容器宽度自适应 1/2/3 列；
                     左右内边距与顶部间距一致（12px） -->
                <div
                  v-if="viewForm === 'card'"
                  class="@container min-h-0 flex-1 overflow-y-auto p-3 [mask-image:linear-gradient(to_bottom,transparent_0,black_10px,black_calc(100%-10px),transparent)]"
                >
                  <div
                    data-gallery-grid
                    class="grid grid-cols-1 gap-3.5 @[460px]:grid-cols-2 @[720px]:grid-cols-3"
                  >
                    <ProjectCard
                      v-for="s in filteredSnapshots"
                      :key="s.config.id"
                      :snapshot="s"
                      :transitioning="transitioningId === s.config.id"
                      :selected="isSelected(s.config.id)"
                      :data-row-id="s.config.id"
                      @open="openDetail(s.config.id)"
                      @select-toggle="toggleSelect(s.config.id)"
                      @select-range="rangeSelectTo(s.config.id)"
                      @menu="showProjectContextMenu(s)"
                    />
                  </div>
                </div>
                <!-- 列表形态（v5 project-list-view.html + 评审增强）：表头移出滚动区
                     常驻吸顶（不再随内容滚走、也脱出 mask 渐隐）；滚动区为 listbox——
                     行是 option，aria-activedescendant 跟随键盘游标，屏幕阅读器可感知位置 -->
                <div
                  v-else
                  class="flex min-h-0 min-w-0 flex-1 flex-col"
                >
                  <div
                    class="mx-3 shrink-0 list-grid border-b-[0.5px] border-hairline py-[9px] pl-3 pr-4 text-[11px] font-semibold tracking-[0.2px] text-ink-muted"
                  >
                    <span aria-hidden="true" />
                    <span>{{ t("list.colName") }}</span>
                    <span>{{ t("list.colPath") }}</span>
                    <span class="text-right">{{ t("list.colPort") }}</span>
                    <span class="text-right">{{ t("list.colUptime") }}</span>
                    <span aria-hidden="true" />
                  </div>
                  <div
                    class="min-h-0 flex-1 overflow-y-auto pt-[10px] [mask-image:linear-gradient(to_bottom,transparent_0,black_10px,black_calc(100%-10px),transparent)]"
                    role="listbox"
                    :aria-label="t('list.ariaList')"
                    :aria-activedescendant="focusedId ? `list-row-${focusedId}` : undefined"
                  >
                    <ProjectListRow
                      v-for="s in filteredSnapshots"
                      :key="s.config.id"
                      :id="`list-row-${s.config.id}`"
                      role="option"
                      :aria-selected="isSelected(s.config.id)"
                      :snapshot="s"
                      :transitioning="transitioningId === s.config.id"
                      :selected="isSelected(s.config.id)"
                      :data-row-id="s.config.id"
                      @open="openDetail(s.config.id)"
                      @open-logs="openDetail(s.config.id, 'logs')"
                      @select-toggle="toggleSelect(s.config.id)"
                      @select-range="rangeSelectTo(s.config.id)"
                      @menu="showProjectContextMenu(s)"
                    />
                  </div>
                </div>
              </div>
            </div>
          </template>

          <!-- CLI 工具清单（Agent 语义并入本域：侧栏名录分组 + 详情反向索引，
               2026-09-29 IA 收敛；自包含容器：不与画廊共享 selection/焦点状态，
               详情语境上报告 TitleBar/侧栏，动作经 ref 代理回来） -->
          <CliToolsPane
            v-else-if="!activeSnapshot && domain === 'tools'"
            ref="cliPaneRef"
            :search="search"
            :filter="toolsFilter"
            :view-form="viewForm"
            @detail-change="cliDetail = $event"
            @selection-change="cliSelectedCount = $event"
            @open-project="onCliOpenProject"
          />

          <!-- 详情页（View Transitions 目标）：两页签；v6 动作归位——对象级高频
               （启停/重启/打开/Finder）在页头动作行（经事件回此处统一执行与
               失败归因；Finder 系 2026-09-29 频率归位对调进动作行） -->
          <ServiceDetail
            v-else-if="activeSnapshot"
            ref="detailRef"
            :snapshot="activeSnapshot"
            :tab="detailTab"
            @start="runDetailAction('start')"
            @stop="runDetailAction('stop')"
            @restart="runDetailAction('restart')"
            @update:tab="detailTab = $event"
            @reveal="revealDetail"
            @open-tool="onDetailOpenTool"
          />
        </main>
    </div>
    </div>

    <!-- 状态栏（v5 §5）：全宽贴底，只放计数/状态，无动作；岛与内容列都终止在其顶线 -->
    <footer
      class="flex h-[26px] shrink-0 items-center border-t-[0.5px] border-hairline bg-sidebar-bg px-4 text-[11px] text-ink-muted"
    >
      {{
            domain === 'tools'
              ? cliSelectedCount > 1
                ? t("status.selected", { n: cliSelectedCount })
                : t("cli.statusCount", { n: clitools.tools.length, m: clitools.updatableCount })
              : selectedIds.length > 1
                ? t("status.selected", { n: selectedIds.length })
                : t("title.count", { n: projects.snapshots.length, m: projects.runningCount })
          }}
      <!-- 错误计数只在项目域（「无法启动」是项目语义；工具域无此状态，
           点击后的 errorsOnly 筛选在工具域也没有可见效果） -->
      <button
        v-if="domain === 'projects' && errorCount > 0"
        type="button"
        tabindex="-1"
        class="ml-1.5 cursor-pointer font-medium transition-colors"
        :class="
          errorsOnly
            ? 'text-ink underline underline-offset-2'
            : 'text-status-error-deep hover:text-status-error'
        "
        :title="errorsOnly ? t('list.showAll') : t('list.errorsOnlyHint')"
        @click="errorsOnly = !errorsOnly"
      >
        · {{ t("title.errorCount", { n: errorCount }) }}{{ errorsOnly ? ` · ${t("list.showAll")}` : "" }}
      </button>
      <!-- 屏幕阅读器播报区：筛选/排序变化后的范围与行数 -->
      <div class="sr-only" role="status" aria-live="polite">{{ liveAnnouncement }}</div>
    </footer>

    <AddProjectDialog
      v-if="showAddDialog"
      :submitting="dialogSubmitting"
      :error="dialogError"
      :initial="editingSnapshot?.config ?? dialogTemplate"
      :command-source="commandSource"
      @close="closeDialog"
      @submit="handleSubmit"
    />

    <!-- 设置对话框（MCP 接入管理 + 语言切换） -->
    <SettingsDialog v-if="settingsOpen" @close="settingsOpen = false" />

    <!-- 容器目录子项目选择器：选定后以子项目身份进创建表单 -->
    <SubprojectPicker
      v-if="subPick"
      :candidates="subPick.candidates"
      @close="subPick = null"
      @select="importSubproject"
    />

    <!-- 全部停止确认：点名将停止的项目，防一键误杀 -->
    <ConfirmDialog
      v-if="stopAllPending"
      danger
      :title="t('app.stopAllConfirmTitle', { n: projects.runningCount })"
      :body="t('app.stopAllConfirmBody', { names: stopAllNames })"
      :confirm-text="t('app.stopAllConfirm')"
      :cancel-text="t('common.cancel')"
      @close="stopAllPending = false"
      @confirm="confirmStopAll"
    />

    <!-- 全局操作结果反馈 -->
    <ToastHost />

    <!-- 拖拽悬停提示层 -->
    <div
      v-if="dragOver"
      class="drag-veil pointer-events-none fixed inset-0 z-50 flex items-center justify-center backdrop-blur-[2px]"
    >
      <div
        class="flex flex-col items-center gap-2.5 rounded-[16px] border-[0.5px] border-dashed border-hairline-strong bg-card-bg px-12 py-9 shadow-[var(--nt-shadow-float)]"
      >
        <FolderOpen class="h-6 w-6 text-ink-muted" :stroke-width="1.5" />
        <span class="text-[13px] font-medium text-ink-secondary">{{ t("app.dropHint") }}</span>
      </div>
    </div>
  </div>
</template>
