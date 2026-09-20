<script setup lang="ts">
import { ArrowDownToLine, Folder, LayoutGrid, Sparkles, SquareArrowOutUpRight } from "@lucide/vue"
import { computed, onBeforeUnmount, onMounted, ref } from "vue"
import { t } from "@/lib/i18n"
import { stackColor } from "@/lib/stacks"

/**
 * 平铺侧栏（v5 project-list.html sidebar 形制）：Projects 组（All projects +
 * 标签，文件夹图标）→ 分隔线 → Stacks 组（固定色圆点）；尾随计数；
 * 选中态为弱底色填充（--selected），禁黑底/强调色填充。
 */

export type SidebarFilter = { group: "all" | "tag" | "stack"; value: string }

const props = defineProps<{
  /** 全部项目数（首项计数） */
  totalCount: number
  /** 标签分组（名 + 计数，App 侧聚合排序） */
  tags: { name: string; count: number }[]
  /** 技术栈分组（名 + 计数） */
  stacks: { name: string; count: number }[]
  /** 当前筛选 */
  filter: SidebarFilter
  /** 窗口焦点态：失焦时选中项整体降调（与卡片/列表行置灰同一语言） */
  windowFocused?: boolean
  /** ---- CLI 工具域（模块 G）：传入即显示工具分区 ---- */
  toolsCount?: number
  toolsUpdatable?: number
  toolsAi?: number
  /** 来源分组（tag 为引擎 source 值；count 聚合） */
  toolsSources?: { tag: string; label: string; count: number }[]
  /** 工具域当前筛选（all | updatable | ai | src:<tag>） */
  toolsFilter?: string
}>()

const emit = defineEmits<{
  select: [filter: SidebarFilter]
  /** 点工具域条目：切到工具视图并应用筛选 */
  selectTools: [filter: string]
}>()

function isActive(group: SidebarFilter["group"], value: string): boolean {
  return props.filter.group === group && props.filter.value === value
}

/** 工具域条目是否选中 */
function toolActive(value: string): boolean {
  return props.toolsFilter === value
}

/** 点工具域条目：落焦（WKWebView 点击不保证落焦）+ 再点取消回「全部工具」 */
function pickTools(value: string, ev?: MouseEvent) {
  ;(ev?.currentTarget as HTMLElement | undefined)?.focus()
  if (toolActive(value)) emit("selectTools", "all")
  else emit("selectTools", value)
}

/** 条目统一键（导航键序 = DOM 序：All → tags → stacks，方向键按此折算前后项） */
function keyOf(group: SidebarFilter["group"], value: string) {
  return `${group}:${value}`
}

function pick(group: SidebarFilter["group"], value: string, ev?: MouseEvent) {
  // WKWebView 鼠标点击按钮不保证落焦（Safari 系行为）：显式聚焦点击项，
  // 否则焦点留在 body、方向键事件到不了容器 keydown——点击后游标失灵的根因
  ;(ev?.currentTarget as HTMLElement | undefined)?.focus()
  // 再点取消：回到全部（与原 chips 交互一致）
  if (isActive(group, value)) emit("select", { group: "all", value: "all" })
  else emit("select", { group, value })
}

const navRef = ref<HTMLElement | null>(null)

const stackDot = computed(() => (name: string) => stackColor(name))

/** 来源身份圆点（与 CliToolsPane 的 SOURCE_META 同一身份色） */
function srcDotClass(tag: string): string {
  switch (tag) {
    case "homebrew":
      return "bg-src-brew"
    case "npm":
      return "bg-src-npm"
    case "cargo":
      return "bg-src-cargo"
    default:
      return "bg-src-plain"
  }
}

/** 条目表（键 → 筛选；导航序 = DOM 序：All → tags → stacks，方向键按此折算前后项） */
const navEntries = computed(() => {
  const list: { key: string; filter: SidebarFilter }[] = [
    { key: keyOf("all", "all"), filter: { group: "all", value: "all" } },
  ]
  for (const tag of props.tags) {
    list.push({ key: keyOf("tag", tag.name), filter: { group: "tag", value: tag.name } })
  }
  for (const stack of props.stacks) {
    list.push({ key: keyOf("stack", stack.name), filter: { group: "stack", value: stack.name } })
  }
  return list
})

const navKeys = computed(() => navEntries.value.map((entry) => entry.key))

/** 键盘游标（区域模型）：容器持有 tabindex，条目 tabindex=-1 不可 Tab；
 *  ↑↓ 移动游标并即时应用筛选（Finder 侧栏惯例：方向键即切换），Enter/空格
 *  同效且不带"再点取消"翻转——键盘永远显示游标所在项。游标是 Vue 状态
 *  而非 DOM 焦点：WKWebView 的 :focus-visible 判定在鼠标交互后不稳，
 *  靠 DOM 焦点驱动高亮会断链；DOM 焦点只负责让按键事件能冒泡到容器 */
const cursorKey = ref<string | null>(null)
/** 区域是否持有键盘焦点：决定游标项是否升为 accent 填充白字（聚焦可见性） */
const navFocused = ref(false)

function navButtons(): HTMLButtonElement[] {
  return Array.from(navRef.value?.querySelectorAll<HTMLButtonElement>(".nav-item") ?? [])
}

/** 游标兜底落点：当前筛选中的条目（macOS 侧栏惯例——进区先亮选中项） */
function fallbackCursor(): string {
  if (props.filter.group !== "all") {
    const key = keyOf(props.filter.group, props.filter.value)
    if (navKeys.value.includes(key)) return key
  }
  return navKeys.value[0] ?? ""
}

function isCursor(group: SidebarFilter["group"], value: string) {
  return cursorKey.value !== null && cursorKey.value === keyOf(group, value)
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
  // Tab 进区（容器自身）：首次落到当前筛选项，之后回上次漫游位置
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
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault()
    idx = (idx + (e.key === "ArrowDown" ? 1 : -1) + keys.length) % keys.length
    cursorKey.value = keys[idx]
    // 即时应用筛选：游标到哪条就显示哪条（Finder 惯例）
    const entry = navEntries.value[idx]
    if (entry) emit("select", entry.filter)
    navButtons()[idx]?.scrollIntoView({ block: "nearest" })
  } else if (e.key === "Enter" || e.key === " ") {
    // 与方向键同语义：直接显示游标项（抑制原生 Space 点击 DOM 焦点按钮）
    e.preventDefault()
    const entry = navEntries.value[idx]
    if (entry) emit("select", entry.filter)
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
    <!-- 平铺侧栏内容（工具条在上方，无头部占位） -->
    <div class="min-h-0 flex-1 overflow-y-auto px-2.5 pt-3 pb-3">
      <!-- Projects 组：All projects（网格图标）+ 各标签（文件夹图标） -->
      <div class="sidebar-label">{{ t("sidebar.projects") }}</div>
      <button
        type="button"
        tabindex="-1"
        class="nav-item"
        :class="{ 'is-active': isActive('all', 'all'), 'is-cursor': isCursor('all', 'all') }"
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
        :class="{ 'is-active': isActive('tag', tag.name), 'is-cursor': isCursor('tag', tag.name) }"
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
            'is-cursor': isCursor('stack', stack.name),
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

      <!-- CLI 工具域（模块 G）：全部 / 可更新 / AI 安装 + 来源分组。
           条目身份色用来源 token（与详情页头同一身份色） -->
      <template v-if="toolsCount !== undefined">
        <div class="sidebar-divider sidebar-label">{{ t("cli.sectionTools") }}</div>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': toolActive('all') }"
          :aria-current="toolActive('all')"
          @click="pickTools('all', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <SquareArrowOutUpRight class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("cli.navAll") }}</span>
          </span>
          <span class="nav-count">{{ toolsCount }}</span>
        </button>
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{ 'is-active': toolActive('updatable') }"
          :aria-current="toolActive('updatable')"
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
          :class="{ 'is-active': toolActive('ai') }"
          :aria-current="toolActive('ai')"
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
            :class="{ 'is-active': toolActive(`src:${src.tag}`) }"
            :aria-current="toolActive(`src:${src.tag}`)"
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
