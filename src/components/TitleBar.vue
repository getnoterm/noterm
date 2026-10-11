<script setup lang="ts">
import {
  Folder,
  Loader2,
  MoreHorizontal,
  PanelLeft,
  Pin,
  Plus,
  RefreshCw,
  Search,
  Wrench,
  X,
} from "@lucide/vue"
import { LogicalPosition } from "@tauri-apps/api/window"
import { onBeforeUnmount, onMounted, ref } from "vue"
import SegGroup from "@/components/SegGroup.vue"
import { t } from "@/lib/i18n"
import { type NativeMenuEntry, popupNativeMenu } from "@/lib/nativeMenu"
import type { ServiceStatus } from "@/lib/types"

const search = defineModel<string>("search", { default: "" })

const props = defineProps<{
  /** 详情页模式：头部出返回键，标题块换条目名（v6 动作归位后 TitleBar 详情态
   *  只留记录级管理：置顶（工具域）+ ⋯ 菜单；对象级高频动作在页头动作行） */
  detailTitle?: string | null
  /** 项目详情页签（Info/Logs 驻 TitleBar，2026-10-11 裁定：页头只留对象级
   *  动作；受控——状态归 App，与 ServiceDetail 的 tab prop 同源） */
  detailTab?: "info" | "logs" | null
  /** 详情项目当前状态（区分项目详情态与工具详情态的分支依据） */
  detailStatus?: ServiceStatus | null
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
  /** 内容域语境：projects 隐藏「检查全部更新」显示「＋」；tools 为
      清单域动作（⟳ 检查全部更新） */
  contextDomain?: ContextDomain
  /** CLI 最新版检查进行中（tools 域 ⟳ 按钮的 spinner；事件回流清零） */
  cliChecking?: boolean
  /** CLI 工具详情语境（tools 域详情态，v6 收敛后只喂 ⋯ 菜单与置顶钮）：
   *  高频动作（更新/检查）在页头动作行；2026-09-29 频率归位对调后 Finder
   *  收进 ⋯ 菜单（工具域低频），此处只剩低频/破坏性项的条件 */
  cliDetail?: {
    name: string
    ignored: boolean
    pinned: boolean
    /** 有二进制路径 → 「在终端中打开」可用（pending 存根无路径） */
    canTerminal: boolean
    /** 有二进制路径 → 「在 Finder 中显示」可用（2026-09-29 频率归位对调：
     *  工具域 Finder 低频，自动作行收进 ⋯ 菜单） */
    canReveal: boolean
    /** 注册表/仓库页可打开 → 「注册表页面」可用 */
    canRegistry: boolean
    /** 来源支持卸载 → ⋯ 菜单出「卸载…」（两步确认的第二步在页面弹确认框） */
    canUninstall: boolean
    /** 独立工具可删（Standalone/Unknown 且无包语义——引擎侧资格镜像）→ ⋯
     *  菜单出「删除工具…」（废纸篓语义，两步确认同卸载） */
    canRemove: boolean
    /** Agent 标记态（2026-09-28 评审 P1-2）：none → 「标记为 Agent」；
     *  auto（自动识别）→ 「标记为普通工具」；manual → 「恢复自动识别」 */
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
  /** 项目详情 ⋯：在默认终端中打开项目工作目录 */
  openDetailTerminal: []
  /** 项目详情 ⋯：在 Finder 中显示（2026-10-11 自页头动作行归位菜单） */
  revealDetail: []
  deleteDetail: []
  /** 项目详情页签切换（Info/Logs） */
  setDetailTab: [tab: "info" | "logs"]
  checkCliUpdates: []
  cliDetailAction: [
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
  ]
  rescanCli: []
  /** 分段控制切域（项目 / 工具） */
  switchDomain: [domain: ContextDomain]
}>()

/** 内容域（两段分段控制的序 = DOM 序） */
export type ContextDomain = "projects" | "tools"
const DOMAINS: readonly ContextDomain[] = ["projects", "tools"] as const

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
 *  工具域 = 视图/设置/重新扫描——批量启停是项目语义，清单域没有
 *  "启动"概念（2026-09-21 验收：工具域菜单里出现"全部启动"）。
 *  视图项的快捷键随当前形态标注目标视图（⌘1 画廊 / ⌘2 列表） */
async function showMoreMenu(e: MouseEvent) {
  const items: NativeMenuEntry[] =
    props.contextDomain === "tools"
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

/** 工具详情态 ⋯ 更多（2026-09-29 v6 收敛；同日 Finder 频率归位对调）：对象级
 *  高频（更新/检查）在页头动作行，菜单只收低频/破坏性/因状态而异——在终端
 *  中打开 / 在 Finder 中显示（工具域低频排查动作，2026-09-29 自动作行收
 *  回菜单——与项目域对调）/ 注册表页面 / 忽略更新检查（↔取消忽略）/
 *  Agent 标记（三态各一项）/ 卸载… / 删除工具…（独立工具，废纸篓语义；
 *  两个破坏性动作均两步确认，第一步意图在此、页面弹确认框；复制路径走
 *  CopyValue 就地不设菜单项）。Agent 标记按当前条目态条件出一项
 *  （2026-09-28 评审 P1-2）：与清单右键同一写入口 */
async function showCliDetailMoreMenu(e: MouseEvent) {
  const d = props.cliDetail
  const items: NativeMenuEntry[] = [
    {
      type: "item",
      id: "terminal",
      label: t("common.openInTerminal"),
      disabled: !d?.canTerminal,
    },
    {
      type: "item",
      id: "reveal",
      label: t("cli.revealInFinder"),
      disabled: !d?.canReveal,
    },
    {
      type: "item",
      id: "registry",
      label: t("cli.registryPage"),
      disabled: !d?.canRegistry,
    },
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
    items.push(
      { type: "separator" },
      { type: "item", id: "uninstall", label: t("cli.uninstallMenu") },
    )
  }
  // 独立工具删除（P1 循环 C）：与卸载互斥的破坏性动作（资格条件天然不相交
  // ——可卸载 = 有包语义来源；可删 = Standalone/Unknown 且无包语义），沉底；
  // 两步确认的第二步在页面弹确认框。红字形制受原生 NSMenu（tauri Menu API）
  // 不支持——与项目域「删除…」同款纯文字，形制差异由确认框 danger 承担
  if (d?.canRemove) {
    items.push({ type: "separator" }, { type: "item", id: "remove", label: t("cli.removeMenu") })
  }
  await popupNativeMenu(
    items,
    (id) => {
      // 回调签名是宽 string；窄化到 emit 的联合类型
      emit(
        "cliDetailAction",
        id as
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
      )
    },
    anchorFor(e),
  )
}

/** 项目详情态 ⋯ 更多（2026-09-29 v6 收敛 + 同日 Finder 频率归位对调）：
 *  启停/重启/打开/Finder 已迁页头动作行（Finder 在项目域是高频——路径
 *  是详情的首要心智），菜单收低频/破坏性——终端打开 / 编辑配置 / 删除…
 *  （复制路径走 CopyValue 就地交互不设菜单项，与工具域对称——§3.1） */
async function showDetailMoreMenu(e: MouseEvent) {
  await popupNativeMenu(
    [
      { type: "item", id: "terminal", label: t("common.openInTerminal") },
      { type: "item", id: "reveal", label: t("detail.tipReveal") },
      { type: "separator" },
      { type: "item", id: "edit", label: t("detail.tipEdit") },
      { type: "separator" },
      { type: "item", id: "delete", label: t("detail.menuDelete") },
    ],
    (id) => {
      if (id === "terminal") emit("openDetailTerminal")
      else if (id === "reveal") emit("revealDetail")
      else if (id === "edit") emit("edit")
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
           图标语义与侧栏一致（Folder=项目，Wrench=工具）；激活段白底浮起，
           切换时滑块平移（全局缓动 --ease-smooth，位移 = 段序×30px）。
           提示随工具栏约定走 :title（附 ⌘P/⌘T 快捷键提示，App 全局 keydown
           的镜像）。键盘模型（macOS 分段控制惯例）：Tab 进组、←/→ 移动并
           激活——这是进入工具域的唯一键盘入口 -->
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
          :title="`${t('sidebar.projects')} (⌘P)`"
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
          :title="`${t('cli.sectionTools')} (⌘T)`"
          :aria-label="t('cli.sectionTools')"
          :aria-pressed="contextDomain === 'tools'"
          @click="emit('switchDomain', 'tools')"
        >
          <Wrench class="h-4 w-4" aria-hidden="true" />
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

      <!-- 项目详情态：Info/Logs 页签驻 TitleBar（2026-10-11 裁定，对齐原型
           工具栏位次——页头只留对象级动作）+ ⋯（Finder/终端/编辑/删除…）。
           页签复用 SegGroup（tablist 模式）：滑块动效/键盘模型与全部分段
           控件同语言（自绘按钮此前无滑块，切页签是硬切——2026-10-11 验收）。
           cliDetail 态无页签，只 ⋯，走下方分支 -->
      <div v-if="detailTitle && detailStatus" class="flex shrink-0 items-center gap-2">
        <SegGroup
          :model-value="detailTab ?? 'info'"
          tablist
          :aria-label="t('detail.pages')"
          :options="[
            { value: 'info', label: t('detail.tabInfo') },
            { value: 'logs', label: t('detail.tabLogs') },
          ]"
          @update:model-value="emit('setDetailTab', $event)"
        />
        <button type="button" class="icon-btn" :title="t('title.more')" @click="showDetailMoreMenu($event)">
          <MoreHorizontal class="h-4 w-4" />
        </button>
      </div>

      <!-- 工具详情态（v6 收敛）：记录级管理 = 置顶外线 + ⋯（终端/注册表/忽略/
           Agent 标记/卸载…）；更新/检查/Finder 已迁页头动作行 -->
      <div v-else-if="detailTitle && cliDetail" class="flex shrink-0 items-center gap-0.5">
        <button
          type="button"
          class="icon-btn"
          :title="t(cliDetail.pinned ? 'cli.unpin' : 'cli.pin')"
          @click="emit('cliDetailAction', 'pin')"
        >
          <Pin class="h-4 w-4" />
        </button>
        <button type="button" class="icon-btn" :title="t('title.more')" @click="showCliDetailMoreMenu($event)">
          <MoreHorizontal class="h-4 w-4" />
        </button>
      </div>

      <!-- 画廊态：＋新建 / ···更多（视图/设置/批量启停收在菜单）；
           工具域语境：＋ 让位给「检查全部更新」（联网显式入口） -->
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
