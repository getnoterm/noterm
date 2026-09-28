<script setup lang="ts">
import {
  ArrowDownToLine,
  Cpu,
  Folder,
  LayoutGrid,
  Sparkles,
  SquareArrowOutUpRight,
} from "@lucide/vue"
import { computed, onBeforeUnmount, onMounted, ref } from "vue"
import { cliSourceMeta } from "@/lib/cliSources"
import { t } from "@/lib/i18n"
import { stackColor } from "@/lib/stacks"

/**
 * 分域侧栏（2026-09-21 定案）：域切换在工具栏分段控制（TitleBar），侧栏只渲染
 * 激活域的筛选组——此前两域平铺会导致双激活态（项目域的筛选与工具域的筛选
 * 同时高亮）。筛选项激活 = accent 文字 + 弱底（v5：强调色只到文字级）。
 */

export type SidebarFilter = { group: "all" | "tag" | "stack"; value: string }
export type SidebarDomain = "projects" | "tools" | "agents"

const props = defineProps<{
  /** 激活域（域条目高亮与筛选组可见性） */
  activeDomain: SidebarDomain
  /** 全部项目数（域条目计数） */
  totalCount: number
  /** 标签分组（名 + 计数，App 侧聚合排序） */
  tags: { name: string; count: number }[]
  /** 技术栈分组（名 + 计数） */
  stacks: { name: string; count: number }[]
  /** 项目域当前筛选 */
  filter: SidebarFilter
  /** 窗口焦点态：失焦时选中项整体降调（与卡片/列表行置灰同一语言） */
  windowFocused?: boolean
  /** ---- CLI 工具域 ---- */
  toolsCount?: number
  toolsUpdatable?: number
  toolsAi?: number
  /** 来源分组（tag 为引擎 source 值；count 聚合） */
  toolsSources?: { tag: string; label: string; count: number }[]
  /** 工具域当前筛选（all | updatable | ai | src:<tag>） */
  toolsFilter?: string
  /** ---- Agents 域 ---- */
  agentsCount?: number
  agentsUpdatable?: number
  agentsAi?: number
  /** Agents 域当前筛选（all | updatable | ai） */
  agentsFilter?: string
}>()

const emit = defineEmits<{
  select: [filter: SidebarFilter]
  /** 点工具域条目：应用筛选（域内） */
  selectTools: [filter: string]
  /** 点 Agent 域条目：应用筛选（域内） */
  selectAgents: [filter: string]
}>()

function isActive(group: SidebarFilter["group"], value: string): boolean {
  return props.filter.group === group && props.filter.value === value
}

/** 工具域条目是否选中 */
function toolActive(value: string): boolean {
  return props.toolsFilter === value
}

/** Agent 域条目是否选中 */
function agentActive(value: string): boolean {
  return props.agentsFilter === value
}

/** 点工具域条目：落焦（WKWebView 点击不保证落焦）+ 再点取消回「全部工具」 */
function pickTools(value: string, ev?: MouseEvent) {
  ;(ev?.currentTarget as HTMLElement | undefined)?.focus()
  if (toolActive(value)) emit("selectTools", "all")
  else emit("selectTools", value)
}

/** 点 Agent 域条目：落焦 + 再点取消回「全部 Agent」 */
function pickAgents(value: string, ev?: MouseEvent) {
  ;(ev?.currentTarget as HTMLElement | undefined)?.focus()
  if (agentActive(value)) emit("selectAgents", "all")
  else emit("selectAgents", value)
}

/** 点项目域筛选项：落焦 + 再点取消回「全部项目」 */
function pick(group: SidebarFilter["group"], value: string, ev?: MouseEvent) {
  // WKWebView 鼠标点击按钮不保证落焦（Safari 系行为）：显式聚焦点击项，
  // 否则焦点留在 body、方向键事件到不了容器 keydown——点击后游标失灵的根因
  ;(ev?.currentTarget as HTMLElement | undefined)?.focus()
  // 再点取消：回到全部（与原 chips 交互一致）
  if (isActive(group, value)) emit("select", { group: "all", value: "all" })
  else emit("select", { group, value })
}

/** 来源身份圆点：与 CliToolsPane 来源文字同表同色（cliSources.ts 权威表；
 *  pnpm/bun 曾在此漂成 plain 灰，2026-09-27 评审修复） */
function srcDotClass(tag: string): string {
  return cliSourceMeta(tag).dot
}

const stackDot = computed(() => (name: string) => stackColor(name))

/** 键盘导航条目（键序 = DOM 序：激活域的筛选项；域切换已上移工具栏分段控制） */
type NavEntry =
  | { key: string; kind: "project"; filter: SidebarFilter }
  | { key: string; kind: "tool"; filter: string }
  | { key: string; kind: "agent"; filter: string }

const navEntries = computed<NavEntry[]>(() => {
  if (props.activeDomain === "projects") {
    const list: NavEntry[] = [
      { key: "all:all", kind: "project", filter: { group: "all", value: "all" } },
    ]
    for (const tag of props.tags) {
      list.push({
        key: `tag:${tag.name}`,
        kind: "project",
        filter: { group: "tag", value: tag.name },
      })
    }
    for (const stack of props.stacks) {
      list.push({
        key: `stack:${stack.name}`,
        kind: "project",
        filter: { group: "stack", value: stack.name },
      })
    }
    return list
  }
  if (props.activeDomain === "agents") {
    return [
      { key: "agent:all", kind: "agent", filter: "all" },
      { key: "agent:updatable", kind: "agent", filter: "updatable" },
      { key: "agent:ai", kind: "agent", filter: "ai" },
    ]
  }
  const list: NavEntry[] = [
    { key: "tool:all", kind: "tool", filter: "all" },
    { key: "tool:updatable", kind: "tool", filter: "updatable" },
    { key: "tool:ai", kind: "tool", filter: "ai" },
  ]
  for (const src of props.toolsSources ?? []) {
    list.push({ key: `tool:src:${src.tag}`, kind: "tool", filter: `src:${src.tag}` })
  }
  return list
})

const navKeys = computed(() => navEntries.value.map((entry) => entry.key))

const navRef = ref<HTMLElement | null>(null)

/** 键盘游标（区域模型）：容器持有 tabindex，条目 tabindex=-1 不可 Tab；
 *  ↑↓ 移动游标并即时应用筛选/切换域（Finder 侧栏惯例），Enter/空格同效。
 *  游标是 Vue 状态而非 DOM 焦点：WKWebView 的 :focus-visible 判定在鼠标
 *  交互后不稳，靠 DOM 焦点驱动高亮会断链 */
const cursorKey = ref<string | null>(null)
/** 区域是否持有键盘焦点：决定游标项是否升为 accent 填充白字（聚焦可见性） */
const navFocused = ref(false)

function navButtons(): HTMLButtonElement[] {
  return Array.from(navRef.value?.querySelectorAll<HTMLButtonElement>(".nav-item") ?? [])
}

/** 游标兜底落点：当前激活条目（macOS 侧栏惯例——进区先亮选中项） */
function fallbackCursor(): string {
  if (props.activeDomain === "projects" && props.filter.group !== "all") {
    const key = `${props.filter.group}:${props.filter.value}`
    if (navKeys.value.includes(key)) return key
  }
  if (props.activeDomain === "tools" && props.toolsFilter && props.toolsFilter !== "all") {
    const key = `tool:${props.toolsFilter}`
    if (navKeys.value.includes(key)) return key
  }
  if (props.activeDomain === "agents" && props.agentsFilter && props.agentsFilter !== "all") {
    const key = `agent:${props.agentsFilter}`
    if (navKeys.value.includes(key)) return key
  }
  return navKeys.value[0] ?? ""
}

function isCursor(key: string) {
  return cursorKey.value !== null && cursorKey.value === key
}

function onNavFocusin() {
  navFocused.value = true
  const btns = navButtons()
  if (btns.length === 0) return
  const cur = btns.indexOf(document.activeElement as HTMLButtonElement)
  if (cur >= 0) {
    // 点击/程序聚焦落在条目上：游标跟过去
    cursorKey.value = btns[cur].dataset.navKey ?? null
    return
  }
  // Tab 进区（容器自身）：首次落到当前激活项，之后回上次漫游位置
  if (cursorKey.value === null || !navKeys.value.includes(cursorKey.value)) {
    cursorKey.value = fallbackCursor()
  }
}

/** 焦点离开侧栏：收起游标高亮与区域聚焦态（accent 填充只随键盘语境出现） */
function onNavFocusout(e: FocusEvent) {
  const to = e.relatedTarget
  if (to instanceof Node && !(e.currentTarget as HTMLElement).contains(to)) {
    cursorKey.value = null
    navFocused.value = false
  }
}

/** 点击侧栏外任何位置：收起键盘游标与区域聚焦视觉。只靠 focusout 不够——
 *  点工具栏按钮等（blur 后焦点回 body，relatedTarget 为 null）不触发
 *  focusout，用户会看到"点这边不熄、点那边熄"的随机表现。
 *  点在侧栏内：直接跑一遍聚焦恢复——焦点已在 nav 上时再次点击不重发
 *  focusin，视觉必须在此恢复 */
function onDocPointerdown(e: PointerEvent) {
  const el = e.target as HTMLElement | null
  if (el && navRef.value?.contains(el)) {
    onNavFocusin()
    return
  }
  cursorKey.value = null
  navFocused.value = false
}

onMounted(() => document.addEventListener("pointerdown", onDocPointerdown))
onBeforeUnmount(() => document.removeEventListener("pointerdown", onDocPointerdown))

function onNavKeydown(e: KeyboardEvent) {
  const keys = navKeys.value
  if (keys.length === 0) return
  const current =
    cursorKey.value !== null && keys.includes(cursorKey.value) ? cursorKey.value : fallbackCursor()
  let idx = keys.indexOf(current)
  const activate = (entry: NavEntry | undefined) => {
    if (!entry) return
    if (entry.kind === "project") emit("select", entry.filter)
    else if (entry.kind === "agent") emit("selectAgents", entry.filter)
    else emit("selectTools", entry.filter)
  }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault()
    idx = (idx + (e.key === "ArrowDown" ? 1 : -1) + keys.length) % keys.length
    cursorKey.value = keys[idx]
    // 即时应用：游标到哪条就切到哪条（Finder 惯例）
    activate(navEntries.value[idx])
    navButtons()[idx]?.scrollIntoView({ block: "nearest" })
  } else if (e.key === "Enter" || e.key === " ") {
    // 与方向键同语义：直接激活游标项（抑制原生 Space 点击 DOM 焦点按钮）
    e.preventDefault()
    activate(navEntries.value[idx])
  }
}
</script>

<template>
  <nav
    ref="navRef"
    class="flex h-full min-h-0 w-full flex-col"
    :class="{ 'nav-blurred': !windowFocused, 'nav-focused': navFocused }"
    :aria-label="t('sidebar.nav')"
    tabindex="0"
    @keydown="onNavKeydown"
    @focusin="onNavFocusin"
    @focusout="onNavFocusout"
  >
    <div class="min-h-0 flex-1 overflow-y-auto px-2.5 pt-3 pb-3">
      <!-- 仅显示激活域的筛选组（域切换在工具栏分段控制；单域可见=无双激活） -->
      <template v-if="activeDomain === 'projects'">
        <div class="sidebar-label">{{ t("sidebar.projects") }}</div>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': isActive('all', 'all'), 'is-cursor': isCursor('all:all') }"
          :aria-current="isActive('all', 'all')"
          data-nav-key="all:all"
          @click="pick('all', 'all', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <LayoutGrid class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("title.allProjects") }}</span>
          </span>
          <span class="nav-count">{{ totalCount }}</span>
        </button>
        <button
          v-for="tag in tags"
          :key="`tag-${tag.name}`"
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': isActive('tag', tag.name), 'is-cursor': isCursor(`tag:${tag.name}`) }"
          :aria-current="isActive('tag', tag.name)"
          :data-nav-key="`tag:${tag.name}`"
          @click="pick('tag', tag.name, $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <Folder class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ tag.name }}</span>
          </span>
          <span class="nav-count">{{ tag.count }}</span>
        </button>

        <!-- 技术栈（固定色圆点） -->
        <template v-if="stacks.length > 0">
          <div class="sidebar-divider sidebar-label">{{ t("sidebar.stacks") }}</div>
          <button
            v-for="stack in stacks"
            :key="`stack-${stack.name}`"
            type="button"
            tabindex="-1"
            class="nav-item"
            :class="{
              'is-active': isActive('stack', stack.name),
              'is-cursor': isCursor(`stack:${stack.name}`),
            }"
            :aria-current="isActive('stack', stack.name)"
            :data-nav-key="`stack:${stack.name}`"
            @click="pick('stack', stack.name, $event)"
          >
            <span class="flex min-w-0 items-center gap-2">
              <span
                class="h-[7px] w-[7px] shrink-0 rounded-full"
                :style="{ backgroundColor: stackDot(stack.name) }"
                aria-hidden="true"
              />
              <span class="truncate">{{ stack.name }}</span>
            </span>
            <span class="nav-count">{{ stack.count }}</span>
          </button>
        </template>
      </template>

      <!-- 工具域筛选组（仅激活域可见） -->
      <template v-else-if="activeDomain === 'tools'">
        <div class="sidebar-label">{{ t("cli.sectionTools") }}</div>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': toolActive('all'), 'is-cursor': isCursor('tool:all') }"
          :aria-current="toolActive('all')"
          data-nav-key="tool:all"
          @click="pickTools('all', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <SquareArrowOutUpRight class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("cli.navAll") }}</span>
          </span>
          <span class="nav-count">{{ toolsCount ?? 0 }}</span>
        </button>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': toolActive('updatable'), 'is-cursor': isCursor('tool:updatable') }"
          :aria-current="toolActive('updatable')"
          data-nav-key="tool:updatable"
          @click="pickTools('updatable', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <ArrowDownToLine class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("cli.navUpdatable") }}</span>
          </span>
          <span class="nav-count">{{ toolsUpdatable ?? 0 }}</span>
        </button>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': toolActive('ai'), 'is-cursor': isCursor('tool:ai') }"
          :aria-current="toolActive('ai')"
          data-nav-key="tool:ai"
          @click="pickTools('ai', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <Sparkles class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("cli.navAiInstalled") }}</span>
          </span>
          <span class="nav-count">{{ toolsAi ?? 0 }}</span>
        </button>

        <template v-if="toolsSources && toolsSources.length > 0">
          <div class="sidebar-divider sidebar-label">{{ t("cli.sources") }}</div>
          <button
            v-for="src in toolsSources"
            :key="`src-${src.tag}`"
            type="button"
            tabindex="-1"
            class="nav-item"
            :class="{ 'is-active': toolActive(`src:${src.tag}`), 'is-cursor': isCursor(`tool:src:${src.tag}`) }"
            :aria-current="toolActive(`src:${src.tag}`)"
            :data-nav-key="`tool:src:${src.tag}`"
            @click="pickTools(`src:${src.tag}`, $event)"
          >
            <span class="flex min-w-0 items-center gap-2">
              <span class="h-[7px] w-[7px] shrink-0 rounded-full" :class="srcDotClass(src.tag)" aria-hidden="true" />
              <span class="truncate">{{ src.label }}</span>
            </span>
            <span class="nav-count">{{ src.count }}</span>
          </button>
        </template>
      </template>

      <!-- Agent 域筛选组（仅激活域可见；与工具域同一份扫描数据的子集视图，
           无来源分组——Agent 的来源分布不是筛选语境） -->
      <template v-else>
        <div class="sidebar-label">{{ t("agents.section") }}</div>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': agentActive('all'), 'is-cursor': isCursor('agent:all') }"
          :aria-current="agentActive('all')"
          data-nav-key="agent:all"
          @click="pickAgents('all', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <Cpu class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("agents.navAll") }}</span>
          </span>
          <span class="nav-count">{{ agentsCount ?? 0 }}</span>
        </button>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': agentActive('updatable'), 'is-cursor': isCursor('agent:updatable') }"
          :aria-current="agentActive('updatable')"
          data-nav-key="agent:updatable"
          @click="pickAgents('updatable', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <ArrowDownToLine class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("cli.navUpdatable") }}</span>
          </span>
          <span class="nav-count">{{ agentsUpdatable ?? 0 }}</span>
        </button>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': agentActive('ai'), 'is-cursor': isCursor('agent:ai') }"
          :aria-current="agentActive('ai')"
          data-nav-key="agent:ai"
          @click="pickAgents('ai', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <Sparkles class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("cli.navAiInstalled") }}</span>
          </span>
          <span class="nav-count">{{ agentsAi ?? 0 }}</span>
        </button>
      </template>
    </div>
  </nav>
</template>

<style scoped>
.sidebar-label {
  padding: 4px 8px 6px;
  font-size: 11px;
  font-weight: 500;
  color: var(--nt-ink-muted);
}

.sidebar-divider {
  margin-top: 12px;
  border-top: 0.5px solid var(--nt-hairline);
  padding-top: 10px;
}

.nav-icon {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
  color: var(--nt-ink-muted);
}

.nav-item {
  display: flex;
  width: 100%;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 1px;
  padding: 6px 8px;
  border-radius: 6px;
  font-size: 13px;
  color: var(--nt-ink-secondary);
  cursor: pointer;
}
.nav-item:hover {
  background: var(--nt-fill-active);
}
/* 键盘游标高亮：弱底 + 主文字（游标是瞬态，不与激活项抢语义）；状态驱动（见 cursorKey 注释） */
.nav-item.is-cursor {
  background: var(--nt-selected);
  color: var(--nt-ink);
}
.nav-item:focus {
  outline: none;
}
/* 激活筛选项：弱底 + accent 文字（强调色只到文字级、自动跟随系统强调色，
   不做备忘录式色块填充——侧栏不作全窗最响元素，v5 禁强调色填充） */
.nav-item.is-active {
  background: var(--nt-selected);
  color: var(--nt-accent);
  font-weight: 500;
}
.nav-item.is-active .nav-icon {
  color: var(--nt-accent);
}
.nav-count {
  font-size: 11px;
  color: var(--nt-ink-muted);
}
.nav-item.is-active .nav-count {
  color: var(--nt-accent);
}

/* 区域持有键盘焦点：游标项升级 accent 填充 + 白字（原生"聚焦选中"的浓度，
   回答"键盘在哪"；焦点离区即降回灰底 accent 字）。置于失焦规则之前——
   窗口失焦的降调优先级更高 */
.nav-focused .nav-item.is-cursor {
  background: var(--nt-accent);
  color: #fff;
}
.nav-focused .nav-item.is-cursor .nav-icon,
.nav-focused .nav-item.is-cursor .nav-count {
  color: #fff;
}
/* 窗口失焦：选中项（激活/游标）整体降调——底转浅、accent 收掉；
   状态切换瞬时落位（原生侧栏习惯，不加过渡） */
.nav-blurred .nav-item.is-active,
.nav-blurred .nav-item.is-cursor {
  background: var(--nt-fill);
  color: var(--nt-ink-secondary);
}
.nav-blurred .nav-item.is-active .nav-icon {
  color: var(--nt-ink-muted);
}
.nav-blurred .nav-item.is-active .nav-count {
  color: var(--nt-ink-muted);
}
</style>
