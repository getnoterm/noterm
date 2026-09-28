<script setup lang="ts">
import {
  ArrowDownToLine,
  BookOpen,
  Cpu,
  ExternalLink,
  Folder,
  Loader2,
  MoreHorizontal,
  PanelLeft,
  Pin,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Search,
  Square,
  SquarePen,
  Wrench,
  X,
} from "@lucide/vue"
import { LogicalPosition } from "@tauri-apps/api/window"
import { onBeforeUnmount, onMounted, ref } from "vue"
import { t } from "@/lib/i18n"
import { type NativeMenuEntry, popupNativeMenu } from "@/lib/nativeMenu"
import type { ServiceStatus } from "@/lib/types"

const search = defineModel<string>("search", { default: "" })

const props = defineProps<{
  /** 详情页模式：头部出返回键与项目操作组，标题块换项目名 */
  detailTitle?: string | null
  /** 详情项目当前状态（副行徽章与启停按钮方向用） */
  detailStatus?: ServiceStatus | null
  /** 详情项目访问入口（「打开」按钮可用性用） */
  detailUrl?: string | null
  /** 是否有项目（无项目时更多菜单禁用） */
  hasProjects: boolean
  /** 全部项目都在运行（更多菜单据此二选一显示 Stop all / Start all） */
  allRunning?: boolean
  /** 画廊视图形态：卡片网格 / 列表行 */
  viewForm: "card" | "list"
  /** 批量启停执行中：操作区显示 spinner */
  batching?: boolean
  /** 批量执行进度：逐项播报"正在启动 2/5" */
  batchProgress?: { done: number; total: number; verb: "start" | "stop" } | null
  /** 内容域语境：projects 隐藏「检查全部更新」显示「＋」；tools/agents 共用
      清单域动作（同一份扫描数据，⟳ 检查全部更新对 Agent 同样成立） */
  contextDomain?: ContextDomain
  /** CLI 最新版检查进行中（tools 域 ⟳ 按钮的 spinner；事件回流清零） */
  cliChecking?: boolean
  /** CLI 工具详情语境（tools 域详情态）：操作组与项目详情组同构——
   *  高频动作（检查/更新/置顶）外线，低频（Finder/复制/忽略/卸载）进 ⋯ 菜单 */
  cliDetail?: {
    name: string
    checking: boolean
    ignored: boolean
    pinned: boolean
    /** 有检查通道（注册表源或自定义检查命令）→ 显示 ⟳；没有就别给哑按钮
     *  （点击只会静默无操作，评审修复） */
    canCheck: boolean
    /** 有二进制路径 → 「在终端中打开」可用（pending 存根无路径） */
    canTerminal: boolean
    /** 有新版本且来源支持 → 显示「更新」（二期） */
    canUpdate: boolean
    /** 更新执行中（局部 spinner） */
    updating: boolean
    /** 来源支持卸载 → ⋯ 菜单出「卸载」（两步确认的第二步在页面弹确认框） */
    canUninstall: boolean
    /** Agent 标记态（2026-09-28 评审 P1-2）：none → 「标记为 Agent」；
     *  auto（自动识别）→ 「标记为普通工具」；manual → 「恢复自动识别」——
     *  详情态此前够不着 kind 三项（只有清单右键有） */
    agentState?: "none" | "auto" | "manual"
  } | null
}>()

const emit = defineEmits<{
  back: []
  toggleSidebar: []
  createBlank: []
  createOpen: []
  edit: []
  startAll: []
  stopAll: []
  openSettings: []
  setViewForm: [form: "card" | "list"]
  startDetail: []
  stopDetail: []
  restartDetail: []
  openDetailUrl: []
  revealDetail: []
  copyDetailPath: []
  /** 项目详情 ⋯：在默认终端中打开项目工作目录 */
  openDetailTerminal: []
  deleteDetail: []
  checkCliUpdates: []
  cliDetailAction: [
    id:
      | "check"
      | "update"
      | "uninstall"
      | "ignore"
      | "pin"
      | "reveal"
      | "copy"
      | "terminal"
      | "help"
      | "markAgent"
      | "markTool"
      | "clearKind",
  ]
  rescanCli: []
  /** 分段控制切域（项目 / 工具 / Agent） */
  switchDomain: [domain: ContextDomain]
}>()

/** 内容域（三域分段控制的序 = DOM 序） */
export type ContextDomain = "projects" | "tools" | "agents"
const DOMAINS: readonly ContextDomain[] = ["projects", "tools", "agents"] as const

/** 分段控制 ←/→ 键盘模型（macOS 惯例）：方向键在段间移动并激活（夹取，
 *  不回绕）。焦点跟到目标段按钮（段按钮常驻 DOM，无需等渲染） */
function onDomainKeydown(e: KeyboardEvent) {
  if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return
  e.preventDefault()
  const cur = DOMAINS.indexOf(props.contextDomain ?? "projects")
  const delta = e.key === "ArrowLeft" ? -1 : 1
  const next = DOMAINS[Math.max(0, Math.min(DOMAINS.length - 1, cur + delta))]
  if (next === props.contextDomain) return
  emit("switchDomain", next)
  const group = e.currentTarget as HTMLElement
  group.querySelector<HTMLButtonElement>(`[data-domain="${next}"]`)?.focus()
}

// ---------- 原生菜单（macOS NSMenu：系统渲染、vibrancy、键盘导航白送） ----------

/** 按钮锚点：菜单出现在按钮下方 8px、左缘对齐按钮左缘 −8px（对齐备忘录）。
 *  muda 的坐标参照系就是 WebView 视图左上角（内部自行换算 y 翻转与屏幕回收），
 *  所以页面 CSS 坐标直接可用——不能再叠加窗口屏幕位置（会整体偏移一个原点）。
 *  越出屏幕右缘时 AppKit 自动回收，无需自己算翻转。 */
function anchorFor(e: MouseEvent) {
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
  return new LogicalPosition(rect.left - 8, rect.bottom + 8)
}

/** ＋ 新建：空白表单 / 打开已有项目（走拖拽同款自动检测流程） */
async function showCreateMenu(e: MouseEvent) {
  await popupNativeMenu(
    [
      { type: "item", id: "blank", label: t("menu.createBlank"), accelerator: "CmdOrCtrl+N" },
      { type: "item", id: "open", label: t("menu.createOpen"), accelerator: "CmdOrCtrl+O" },
    ],
    (id) => {
      if (id === "blank") emit("createBlank")
      else emit("createOpen")
    },
    anchorFor(e),
  )
}

/** ⋯ 更多：域感知。项目域 = 视图/设置/批量启停（全跑 → Stop all）；
 *  工具/Agent 域 = 视图/设置/重新扫描——批量启停是项目语义，清单域没有
 *  "启动"概念（2026-09-21 验收：工具域菜单里出现"全部启动"）；Agent 与
 *  工具同源（同一份扫描），重新扫描语义相同。
 *  视图项的快捷键随当前形态标注目标视图（⌘1 画廊 / ⌘2 列表） */
async function showMoreMenu(e: MouseEvent) {
  const items: NativeMenuEntry[] =
    props.contextDomain === "tools" || props.contextDomain === "agents"
      ? [
          {
            type: "item",
            id: "view",
            label: props.viewForm === "card" ? t("menu.switchToList") : t("menu.switchToGallery"),
            accelerator: props.viewForm === "card" ? "CmdOrCtrl+2" : "CmdOrCtrl+1",
          },
          { type: "item", id: "settings", label: t("menu.settings"), accelerator: "CmdOrCtrl+," },
          { type: "separator" },
          { type: "item", id: "rescanCli", label: t("cli.rescan") },
        ]
      : [
          {
            type: "item",
            id: "view",
            label: props.viewForm === "card" ? t("menu.switchToList") : t("menu.switchToGallery"),
            accelerator: props.viewForm === "card" ? "CmdOrCtrl+2" : "CmdOrCtrl+1",
          },
          { type: "item", id: "settings", label: t("menu.settings"), accelerator: "CmdOrCtrl+," },
          { type: "separator" },
          props.allRunning
            ? { type: "item", id: "stopAll", label: t("menu.stopAll") }
            : { type: "item", id: "startAll", label: t("menu.startAll") },
        ]
  await popupNativeMenu(
    items,
    (id) => {
      if (id === "view") emit("setViewForm", props.viewForm === "card" ? "list" : "card")
      else if (id === "settings") emit("openSettings")
      else if (id === "startAll") emit("startAll")
      else if (id === "stopAll") emit("stopAll")
      else if (id === "rescanCli") emit("rescanCli")
    },
    anchorFor(e),
  )
}

/** 工具详情态 ⋯ 更多：低频操作收进菜单（2026-09-21 验收），高频的
 *  检查/更新/置顶留在外线；卸载是破坏性动作，进菜单（第一步意图），页面
 *  弹确认框完成两步确认（归因修正在详情归因行点击值区打开，2026-09-24）。
 *  Agent 标记按当前条目态条件出一项（2026-09-28 评审 P1-2）：与清单
 *  右键同一写入口，三种状态各给当前有意义的那一个 */
async function showCliDetailMoreMenu(e: MouseEvent) {
  const d = props.cliDetail
  const items: NativeMenuEntry[] = [
    { type: "item", id: "reveal", label: t("cli.revealInFinder") },
    {
      type: "item",
      id: "terminal",
      label: t("common.openInTerminal"),
      disabled: !d?.canTerminal,
    },
    { type: "item", id: "copy", label: t("cli.copyPath") },
    { type: "separator" },
    {
      type: "item",
      id: "ignore",
      label: t((d?.ignored ?? false) ? "cli.unignoreUpdates" : "cli.ignoreUpdates"),
    },
  ]
  // Agent 标记（cli-user.json kind；终局覆盖扫描识别）
  if (d) {
    const kindItem: NativeMenuEntry =
      d.agentState === "manual"
        ? { type: "item", id: "clearKind", label: t("cli.clearAgentMark") }
        : d.agentState === "auto"
          ? { type: "item", id: "markTool", label: t("cli.markAsTool") }
          : { type: "item", id: "markAgent", label: t("cli.markAsAgent") }
    items.push({ type: "separator" }, kindItem)
  }
  if (d?.canUninstall) {
    items.push({ type: "separator" }, { type: "item", id: "uninstall", label: t("cli.uninstall") })
  }
  await popupNativeMenu(
    items,
    (id) => {
      if (
        id === "reveal" ||
        id === "terminal" ||
        id === "copy" ||
        id === "ignore" ||
        id === "uninstall" ||
        id === "markAgent" ||
        id === "markTool" ||
        id === "clearKind"
      ) {
        emit("cliDetailAction", id)
      }
    },
    anchorFor(e),
  )
}

/** 详情态 ⋯ 更多：Finder 显示 / 复制路径 / 删除（删除由确认对话框把关） */
async function showDetailMoreMenu(e: MouseEvent) {
  await popupNativeMenu(
    [
      { type: "item", id: "reveal", label: t("detail.tipReveal") },
      { type: "item", id: "terminal", label: t("common.openInTerminal") },
      { type: "item", id: "copy", label: t("ctx.copyPath") },
      { type: "separator" },
      { type: "item", id: "delete", label: t("ctx.delete") },
    ],
    (id) => {
      if (id === "reveal") emit("revealDetail")
      else if (id === "terminal") emit("openDetailTerminal")
      else if (id === "copy") emit("copyDetailPath")
      else emit("deleteDetail")
    },
    anchorFor(e),
  )
}

/** 工具条按钮点击后交还焦点：WKWebView 里鼠标点击会留焦点在按钮上，此后
 *  焦点被弹层/窗口带走、再经 Esc（键盘路径）还回来时 :focus-visible 会误判
 *  为键盘来源，给鼠标点的按钮挂上蓝色焦点环。e.detail=0 是键盘 Enter 激活的
 *  合成 click——那才是真键盘来源，不能抢（与 ProjectListRow.runAction 同款坑） */
function onToolbarClick(e: MouseEvent) {
  if (e.detail === 0) return
  ;(e.target as HTMLElement).closest("button")?.blur()
}

// 搜索框：清除按钮 + Esc 清空；⌘F 由 App 经 focusSearch 聚焦
const searchInput = ref<HTMLInputElement | null>(null)

function clearSearch() {
  search.value = ""
  searchInput.value?.focus()
}

defineExpose({
  focusSearch: () => searchInput.value?.focus(),
})

// 搜索框失焦兜底：工具条是 data-tauri-drag-region，点击被原生层接管做窗口拖动，
// webview 的默认失焦被吞——捕获段全局 pointerdown，点在搜索容器外就主动 blur。
const searchBoxRef = ref<HTMLElement | null>(null)

function onDocPointerdownBlur(e: Event) {
  if (!searchInput.value) return
  const node = e.target
  if (node instanceof Node && searchBoxRef.value?.contains(node)) return
  searchInput.value.blur()
}

onMounted(() => {
  window.addEventListener("pointerdown", onDocPointerdownBlur, true)
})
onBeforeUnmount(() => {
  window.removeEventListener("pointerdown", onDocPointerdownBlur, true)
})
</script>

<template>
  <!-- 全宽工具条整体提为一个 VT 图层（v5：toolbar 通条，两态等高等底色）。
       铁律：两态切换的元素一律瞬时落位，禁止携带 CSS/Vue 过渡——
       View Transition 期间真实 DOM 被快照覆盖，在途过渡不可见，还会让
       新快照截到过渡起点，揭幕瞬间硬切（pop 的根因）。动画全交给快照。
       注意：view-transition-name 会让本容器成为独立 stacking context，
       层级必须由本容器自己扛（relative z-40）。 -->
  <div class="vt-header relative z-40">
    <!-- 通条工具行（v5 project-list.html）：红绿灯悬左上（16..68，pl-80 让位），
         侧栏开关紧随；（详情态）返回键；右侧动作/搜索保持现状 -->
    <header
      data-tauri-drag-region="deep"
      class="relative z-40 flex h-[52px] shrink-0 items-center gap-1 border-b-[0.5px] pr-4 pl-[80px]"
      :class="
        detailTitle
          ? 'border-b-transparent bg-card-bg'
          : 'border-b-hairline bg-sidebar-bg'
      "
      @click="onToolbarClick"
    >
      <!-- 工具栏区域模型：画廊态唯一 Tab 停靠点是搜索框（⌘F 同落点），
           其余按钮 tabindex=-1（点击照常可用）——Tab 只切区域不进元素 -->
      <button
        type="button"
        class="icon-btn"
        :title="t('sidebar.toggle')"
        :aria-label="t('sidebar.toggle')"
        tabindex="-1"
        @click="emit('toggleSidebar')"
      >
        <PanelLeft class="h-4 w-4" />
      </button>

      <!-- 返回键固定位（w-7 = icon-btn 宽）：详情态出返回键，画廊态留空——
           分段控制与右区动作不随态跳位（2026-09-21 验收定案） -->
      <div class="flex w-7 shrink-0 justify-center">
        <button
          v-if="detailTitle"
          type="button"
          class="icon-btn"
          :title="t('title.backToGallery')"
          @click="emit('back')"
        >
          <svg class="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M15 19l-7-7 7-7" />
          </svg>
        </button>
      </div>

      <!-- 域切换分段控制（常驻左区，详情态也可直接切域：切走即收详情）。
           图标语义与侧栏一致（Folder=项目，Wrench=工具，Cpu=Agent）；激活段
           白底浮起，切换时滑块平移（全局缓动 --ease-smooth，位移 = 段序×30px）。
           提示随工具栏约定走 :title。键盘模型（macOS 分段控制惯例）：Tab 进
           组、←/→ 移动并激活——这是进入工具/Agent 域的唯一键盘入口 -->
      <div
        class="relative flex h-8 shrink-0 items-center gap-0.5 rounded-[8px] bg-fill p-[2px]"
        role="group"
        :aria-label="t('sidebar.domainSwitch')"
        @keydown="onDomainKeydown"
      >
        <span
          class="absolute left-[2px] top-[2px] h-7 w-7 rounded-[6px] border-[0.5px] border-hairline bg-card-bg shadow-[var(--nt-shadow-thumb)] transition-transform duration-200 ease-smooth"
          :style="{
            transform: `translateX(${DOMAINS.indexOf(contextDomain ?? 'projects') * 30}px)`,
          }"
          aria-hidden="true"
        />
        <button
          type="button"
          data-domain="projects"
          class="relative z-10 flex h-7 w-7 items-center justify-center rounded-[6px] transition-colors"
          :class="contextDomain === 'projects' ? 'text-ink' : 'text-ink-muted hover:text-ink'"
          :title="t('sidebar.projects')"
          :aria-label="t('sidebar.projects')"
          :aria-pressed="contextDomain === 'projects'"
          @click="emit('switchDomain', 'projects')"
        >
          <Folder class="h-4 w-4" aria-hidden="true" />
        </button>
        <button
          type="button"
          data-domain="tools"
          class="relative z-10 flex h-7 w-7 items-center justify-center rounded-[6px] transition-colors"
          :class="contextDomain === 'tools' ? 'text-ink' : 'text-ink-muted hover:text-ink'"
          :title="t('cli.sectionTools')"
          :aria-label="t('cli.sectionTools')"
          :aria-pressed="contextDomain === 'tools'"
          @click="emit('switchDomain', 'tools')"
        >
          <Wrench class="h-4 w-4" aria-hidden="true" />
        </button>
        <button
          type="button"
          data-domain="agents"
          class="relative z-10 flex h-7 w-7 items-center justify-center rounded-[6px] transition-colors"
          :class="contextDomain === 'agents' ? 'text-ink' : 'text-ink-muted hover:text-ink'"
          :title="t('agents.section')"
          :aria-label="t('agents.section')"
          :aria-pressed="contextDomain === 'agents'"
          @click="emit('switchDomain', 'agents')"
        >
          <Cpu class="h-4 w-4" aria-hidden="true" />
        </button>
      </div>


      <div class="min-w-4 flex-1" data-tauri-drag-region />

      <!-- 批量启停执行中：可见进度反馈（spinner + 逐项计数） -->
      <div v-if="batching" class="flex shrink-0 items-center gap-1.5 pr-1">
        <Loader2 class="h-4 w-4 shrink-0 animate-spin text-ink-muted" />
        <span v-if="batchProgress" class="text-[11px] whitespace-nowrap text-ink-secondary">
          {{
            t(batchProgress.verb === "start" ? "title.batchStart" : "title.batchStop", {
              done: batchProgress.done,
              total: batchProgress.total,
            })
          }}
        </span>
      </div>

      <!-- 详情态：项目操作组（v5：中性图标，启停不按状态着色）。
           顺序：编辑 · 打开 · 启停 · 重启 · 更多（编辑为详情页主要功能，外置不收进菜单） -->
      <div v-if="detailTitle && detailStatus" class="flex shrink-0 items-center gap-0.5">
        <button type="button" class="icon-btn" :title="t('detail.tipEdit')" @click="emit('edit')">
          <SquarePen class="h-4 w-4" />
        </button>
        <button
          type="button"
          class="icon-btn"
          :title="t('detail.tipOpenUrl')"
          :disabled="!detailUrl || detailStatus !== 'running'"
          @click="emit('openDetailUrl')"
        >
          <ExternalLink class="h-4 w-4" />
        </button>
        <button
          type="button"
          class="icon-btn"
          :disabled="detailStatus === 'starting'"
          :title="detailStatus === 'running' || detailStatus === 'starting' ? t('common.stop') : t('common.start')"
          @click="detailStatus === 'running' || detailStatus === 'starting' ? emit('stopDetail') : emit('startDetail')"
        >
          <Loader2 v-if="detailStatus === 'starting'" class="h-4 w-4 animate-spin" />
          <Square v-else-if="detailStatus === 'running'" class="h-4 w-4" />
          <Play v-else class="h-4 w-4" />
        </button>
        <button type="button" class="icon-btn" :title="t('detail.tipRestart')" @click="emit('restartDetail')">
          <RotateCw class="h-4 w-4" />
        </button>
        <button type="button" class="icon-btn" :title="t('title.more')" @click="showDetailMoreMenu($event)">
          <MoreHorizontal class="h-4 w-4" />
        </button>
      </div>

      <!-- 工具详情态：CLI 操作组（与项目操作组同构：高频外线 ⟳/⬇更新/📌置顶，
           低频的 Finder/复制/忽略/卸载收进 ⋯ 菜单；执行中转 spinner） -->
      <div v-else-if="detailTitle && cliDetail" class="flex shrink-0 items-center gap-0.5">
        <button
          v-if="cliDetail.canCheck"
          type="button"
          class="icon-btn"
          :title="t('cli.checkUpdates')"
          @click="emit('cliDetailAction', 'check')"
        >
          <Loader2 v-if="cliDetail.checking" class="h-4 w-4 animate-spin" />
          <RefreshCw v-else class="h-4 w-4" />
        </button>
        <button
          v-if="cliDetail.canUpdate"
          type="button"
          class="icon-btn"
          :disabled="cliDetail.updating"
          :title="t('cli.update')"
          @click="emit('cliDetailAction', 'update')"
        >
          <Loader2 v-if="cliDetail.updating" class="h-4 w-4 animate-spin" />
          <ArrowDownToLine v-else class="h-4 w-4" />
        </button>
        <button
          type="button"
          class="icon-btn"
          :title="t(cliDetail.pinned ? 'cli.unpin' : 'cli.pin')"
          @click="emit('cliDetailAction', 'pin')"
        >
          <Pin class="h-4 w-4" />
        </button>
        <!-- 帮助手册：实时跑 help 三通道拉全文，详情内面板呈现（再点收起）；
             无路径的 pending 存根不给入口 -->
        <button
          v-if="cliDetail.canTerminal"
          type="button"
          class="icon-btn"
          :title="t('cli.helpManual')"
          @click="emit('cliDetailAction', 'help')"
        >
          <BookOpen class="h-4 w-4" />
        </button>
        <button type="button" class="icon-btn" :title="t('title.more')" @click="showCliDetailMoreMenu($event)">
          <MoreHorizontal class="h-4 w-4" />
        </button>
      </div>

      <!-- 画廊态：＋新建 / ···更多（视图/设置/批量启停收在菜单）；
           工具/Agent 域语境：＋ 让位给「检查全部更新」（联网显式入口） -->
      <div v-if="!detailTitle" class="flex shrink-0 items-center gap-0.5">
        <button
          v-if="contextDomain === 'projects'"
          type="button"
          class="icon-btn"
          :title="t('title.addProject')"
          aria-haspopup="menu"
          tabindex="-1"
          @click="showCreateMenu($event)"
        >
          <Plus class="h-4 w-4" />
        </button>
        <button
          v-else
          type="button"
          class="icon-btn"
          :title="t('cli.checkAllUpdates')"
          tabindex="-1"
          @click="emit('checkCliUpdates')"
        >
          <Loader2 v-if="cliChecking" class="h-4 w-4 animate-spin" />
          <RefreshCw v-else class="h-4 w-4" />
        </button>
        <button
          type="button"
          class="icon-btn"
          :title="t('title.more')"
          :disabled="contextDomain === 'projects' && !hasProjects"
          aria-haspopup="menu"
          tabindex="-1"
          @click="showMoreMenu($event)"
        >
          <MoreHorizontal class="h-4 w-4" />
        </button>

        <!-- 搜索（画廊态）：失焦灰底凹陷轨道，聚焦浮起白底 + accent 外圈
             （与 .field-input 聚焦态同语言：边框透明避免双线） -->
        <div
          ref="searchBoxRef"
          class="ml-1.5 flex h-[28px] w-[180px] items-center gap-1.5 rounded-[6px] border-[0.5px] border-hairline bg-fill px-2.5 transition-colors focus-within:border-transparent focus-within:bg-card-bg focus-within:shadow-[0_0_0_2px_var(--nt-accent)]"
          :title="`⌘F · ${t('title.search')}`"
        >
          <Search class="h-3.5 w-3.5 shrink-0 text-ink-muted" />
          <input
            ref="searchInput"
            v-model="search"
            type="text"
            data-search-input
            autocapitalize="off"
            autocorrect="off"
            spellcheck="false"
            autocomplete="off"
            :placeholder="t('title.search')"
            :aria-label="t('title.search')"
            class="w-full border-none bg-transparent py-1 text-[12.5px] leading-none text-ink outline-none placeholder:text-ink-muted"
            @keydown.esc.prevent="clearSearch"
          />
          <!-- 清除按钮：有输入时出现，不留死胡同；Tab 不停靠（区域模型，点击照常） -->
          <button
            v-if="search"
            type="button"
            class="focus-ring -mr-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-[6px] text-ink-muted transition-colors hover:bg-fill-hover hover:text-ink"
            :title="t('app.clearSearch')"
            :aria-label="t('app.clearSearch')"
            tabindex="-1"
            @click="clearSearch"
          >
            <X class="h-3 w-3" />
          </button>
        </div>
      </div>
    </header>
  </div>
</template>
