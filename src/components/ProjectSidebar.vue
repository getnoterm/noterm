<script setup lang="ts">
import { ArrowDownToLine, Bot, CirclePlay, LayoutGrid, Tag } from "@lucide/vue"
import { computed, onBeforeUnmount, onMounted, ref } from "vue"
import { cliSourceMeta } from "@/lib/cliSources"
import { t } from "@/lib/i18n"
import { stackColor } from "@/lib/stacks"

/**
 * Domain-scoped sidebar: domain switching lives in the toolbar segmented
 * control (TitleBar) and the sidebar renders only the active domain's filter
 * groups — rendering both domains flat produces double active states (a
 * projects filter and a tools filter highlighted at once). An active filter
 * item = accent text + faint fill (accent stops at text level).
 */

/**
 * Projects-domain filter. `status` is a live-state filter (the "Running"
 * entry); `tag` / `stack` are grouping filters. All groups are mutually
 * exclusive — one entry is selected at a time.
 */
export type SidebarFilter = { group: "all" | "status" | "tag" | "stack"; value: string }
export type SidebarDomain = "projects" | "tools"

const props = defineProps<{
  /** Active domain (drives entry highlighting and filter-group visibility) */
  activeDomain: SidebarDomain
  /** Total project count (entry counter) */
  totalCount: number
  /** Running projects (the "Running" entry counter; same predicate as the status bar count) */
  runningCount: number
  /** Tag groups (name + count, aggregated and sorted on the App side) */
  tags: { name: string; count: number }[]
  /** Stack groups (name + count) */
  stacks: { name: string; count: number }[]
  /** Current projects-domain filter */
  filter: SidebarFilter
  /** Window focus state: the selected item dims overall while unfocused (same language as card/list-row graying) */
  windowFocused?: boolean
  /** ---- CLI tools domain ---- */
  toolsCount?: number
  toolsUpdatable?: number
  /** Count of recognized Agents (identity semantics: tools with an agent_confidence value) */
  toolsAgentsCount?: number
  /** Source groups (tag is the engine source value; count is aggregated) */
  toolsSources?: { tag: string; label: string; count: number }[]
  /** Current tools-domain filter (all | updatable | agents | src:<tag>) */
  toolsFilter?: string
}>()

const emit = defineEmits<{
  select: [filter: SidebarFilter]
  /** Tools entry click: apply the filter (within the domain) */
  selectTools: [filter: string]
}>()

function isActive(group: SidebarFilter["group"], value: string): boolean {
  return props.filter.group === group && props.filter.value === value
}

/** The Running entry is live while anything runs: its play icon takes the
 *  accent and the count becomes a solid accent badge; at zero the entry
 *  reads like every other one */
const isLive = computed(() => props.runningCount > 0)

/** Whether a tools-domain entry is selected */
function toolActive(value: string): boolean {
  return props.toolsFilter === value
}

/** Tools entry click: focus it (WKWebView clicks don't guarantee focus) +
 *  clicking again toggles back to "All tools". The cursor lands on the
 *  **selection result** (not the clicked entry): on toggle-off the selection
 *  is already back at "All tools", and a cursor lingering on the old entry
 *  double-highlights against the selection (a real on-device screenshot
 *  incident) */
function pickTools(value: string, ev?: MouseEvent) {
  ;(ev?.currentTarget as HTMLElement | undefined)?.focus()
  const next = toolActive(value) ? "all" : value
  emit("selectTools", next)
  cursorKey.value = `tool:${next}`
}

/** Projects filter click: focus it + clicking again toggles back to "All
 *  projects"; the cursor lands on the selection result (same reasoning as
 *  pickTools — WKWebView mouse clicks on buttons don't guarantee focus:
 *  explicitly focus the clicked item, otherwise focus stays on body and
 *  arrow-key events never reach the container keydown — the root cause of a
 *  dead cursor after clicking) */
function pick(group: SidebarFilter["group"], value: string, ev?: MouseEvent) {
  ;(ev?.currentTarget as HTMLElement | undefined)?.focus()
  const next: SidebarFilter = isActive(group, value)
    ? { group: "all", value: "all" }
    : { group, value }
  emit("select", next)
  cursorKey.value = `${next.group}:${next.value}`
}

/** Source identity dot: same table and colors as the CliToolsPane source text
 *  (cliSources.ts is the authoritative table; pnpm/bun once drifted to plain
 *  gray here) */
function srcDotClass(tag: string): string {
  return cliSourceMeta(tag).dot
}

const stackDot = computed(() => (name: string) => stackColor(name))

/** Keyboard navigation entries (key order = DOM order: the active domain's
 *  entries; domain switching lives in the toolbar segmented control). The
 *  Agents directory entry kind=agent carries a name (action semantics) and
 *  diverges from filter entries */
type NavEntry =
  | { key: string; kind: "project"; filter: SidebarFilter }
  | { key: string; kind: "tool"; filter: string }

const navEntries = computed<NavEntry[]>(() => {
  if (props.activeDomain === "projects") {
    const list: NavEntry[] = [
      { key: "all:all", kind: "project", filter: { group: "all", value: "all" } },
      { key: "status:running", kind: "project", filter: { group: "status", value: "running" } },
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
  const list: NavEntry[] = [
    { key: "tool:all", kind: "tool", filter: "all" },
    { key: "tool:updatable", kind: "tool", filter: "updatable" },
    { key: "tool:agents", kind: "tool", filter: "agents" },
  ]
  for (const src of props.toolsSources ?? []) {
    list.push({ key: `tool:src:${src.tag}`, kind: "tool", filter: `src:${src.tag}` })
  }
  return list
})

const navKeys = computed(() => navEntries.value.map((entry) => entry.key))

const navRef = ref<HTMLElement | null>(null)

/** Keyboard cursor (region model): the container holds the tabindex, entries
 *  are tabindex=-1 and unreachable via Tab; ↑↓ moves the cursor and applies
 *  the filter/switches domain immediately (Finder sidebar convention),
 *  Enter/Space do the same. The cursor is Vue state, not DOM focus:
 *  WKWebView's :focus-visible judgment is unstable after mouse interaction,
 *  and driving the highlight from DOM focus breaks the chain.
 *  **The cursor and the selection show at most one highlight at a time**:
 *  arrows activate immediately (the selection follows the cursor wherever it
 *  goes), and after a mouse click the cursor lands directly on the selection
 *  result — at rest the two necessarily coincide; the cursor style (faint
 *  fill, gray text) is visible only during momentary roaming and never
 *  competes with the selection */
const cursorKey = ref<string | null>(null)

function navButtons(): HTMLButtonElement[] {
  return Array.from(navRef.value?.querySelectorAll<HTMLButtonElement>(".nav-item") ?? [])
}

/** Cursor fallback landing: the currently active entry (macOS sidebar convention — light up the selection when entering the region) */
function fallbackCursor(): string {
  if (props.activeDomain === "projects" && props.filter.group !== "all") {
    const key = `${props.filter.group}:${props.filter.value}`
    if (navKeys.value.includes(key)) return key
  }
  if (props.activeDomain === "tools" && props.toolsFilter && props.toolsFilter !== "all") {
    const key = `tool:${props.toolsFilter}`
    if (navKeys.value.includes(key)) return key
  }
  return navKeys.value[0] ?? ""
}

function isCursor(key: string) {
  return cursorKey.value !== null && cursorKey.value === key
}

/** Whether a nav key matches the current selection (the cursor alignment
 *  baseline: if the DOM focus landing isn't the selected entry — a leftover
 *  toggle-off click, or the restorative focus on window re-activation — the
 *  cursor always falls back to the selection) */
function isActiveKey(key: string): boolean {
  if (props.activeDomain === "projects") {
    return key === `${props.filter.group}:${props.filter.value}`
  }
  return key === `tool:${props.toolsFilter ?? "all"}`
}

function onNavFocusin() {
  const btns = navButtons()
  if (btns.length === 0) return
  const cur = btns.indexOf(document.activeElement as HTMLButtonElement)
  if (cur >= 0) {
    // Click/programmatic focus landing on an entry: move the cursor there —
    // only when the landing is the selected entry. Restorative focus
    // (restoreRegionFocus) hits the last-clicked entry, which after
    // toggle-off is no longer the selection; following it would be a second
    // highlight (a real on-device screenshot incident)
    const key = btns[cur].dataset.navKey ?? null
    if (key && isActiveKey(key)) {
      cursorKey.value = key
      return
    }
  }
  // Tab into the region (the container itself): first time lands on the active entry, afterwards returns to the last roaming position
  if (cursorKey.value === null || !navKeys.value.includes(cursorKey.value)) {
    cursorKey.value = fallbackCursor()
  }
}

/** Focus leaves the sidebar: fold the cursor highlight (the accent text belongs to the selection, not the cursor) */
function onNavFocusout(e: FocusEvent) {
  const to = e.relatedTarget
  if (to instanceof Node && !(e.currentTarget as HTMLElement).contains(to)) {
    cursorKey.value = null
  }
}

/** Click anywhere outside the sidebar: fold the keyboard cursor. focusout
 *  alone isn't enough — clicking toolbar buttons etc. (focus returns to body
 *  after blur, relatedTarget is null) fires no focusout, and users would see
 *  the random behavior "clicking here doesn't dim it, clicking there does".
 *  Click inside the sidebar: run the focus restoration directly — when focus
 *  is already on nav, another click refires no focusin, so the visual must be
 *  restored here */
function onDocPointerdown(e: PointerEvent) {
  const el = e.target as HTMLElement | null
  if (el && navRef.value?.contains(el)) {
    onNavFocusin()
    return
  }
  cursorKey.value = null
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
    else emit("selectTools", entry.filter)
  }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault()
    idx = (idx + (e.key === "ArrowDown" ? 1 : -1) + keys.length) % keys.length
    cursorKey.value = keys[idx]
    // Apply immediately: wherever the cursor goes, the filter follows (Finder convention)
    activate(navEntries.value[idx])
    navButtons()[idx]?.scrollIntoView({ block: "nearest" })
  } else if (e.key === "Enter" || e.key === " ") {
    // Same semantics as the arrows: activate the cursor entry directly (suppresses the native Space click on the DOM-focused button)
    e.preventDefault()
    activate(navEntries.value[idx])
  }
}
</script>

<template>
  <nav
    ref="navRef"
    class="flex h-full min-h-0 w-full flex-col"
    :class="{ 'nav-blurred': !windowFocused }"
    :aria-label="t('sidebar.nav')"
    tabindex="0"
    @keydown="onNavKeydown"
    @focusin="onNavFocusin"
    @focusout="onNavFocusout"
  >
    <div class="min-h-0 flex-1 overflow-y-auto px-2.5 pt-3 pb-3">
      <!-- Show only the active domain's filter groups (domain switching lives in the toolbar segmented control; one visible domain = no double active) -->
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
        <!-- Running: live-state filter. While anything runs the play icon
             takes the accent and the count becomes a solid accent badge
             (live state readable at a glance); at zero the entry reads like
             every other one -->
        <button
          type="button"
          tabindex="-1"
          class="nav-item"
          :class="{
            'is-active': isActive('status', 'running'),
            'is-cursor': isCursor('status:running'),
            'is-live': isLive,
          }"
          :aria-current="isActive('status', 'running')"
          data-nav-key="status:running"
          @click="pick('status', 'running', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <CirclePlay class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("sidebar.running") }}</span>
          </span>
          <span class="nav-count" :class="{ 'nav-badge': isLive }">{{ runningCount }}</span>
        </button>

        <!-- Tags (grouping filters): their own labeled section behind a
             hairline, never a continuation of the Projects group -->
        <template v-if="tags.length > 0">
          <div class="sidebar-divider sidebar-label">{{ t("sidebar.tags") }}</div>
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
              <Tag class="nav-icon" aria-hidden="true" />
              <span class="truncate">{{ tag.name }}</span>
            </span>
            <span class="nav-count">{{ tag.count }}</span>
          </button>
        </template>

        <!-- Stacks (fixed-color dots) -->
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

      <!-- Tools-domain filter groups (only the active domain is visible) -->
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
            <LayoutGrid class="nav-icon" aria-hidden="true" />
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
          :class="{ 'is-active': toolActive('agents'), 'is-cursor': isCursor('tool:agents') }"
          :aria-current="toolActive('agents')"
          data-nav-key="tool:agents"
          @click="pickTools('agents', $event)"
        >
          <span class="flex min-w-0 items-center gap-2">
            <Bot class="nav-icon" aria-hidden="true" />
            <span class="truncate">{{ t("cli.navAgents") }}</span>
          </span>
          <span class="nav-count">{{ toolsAgentsCount ?? 0 }}</span>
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
/* Keyboard cursor highlight: faint fill + primary text (a lightweight
   indicator, no solid accent fill — accent stops at text level; at rest the
   cursor coincides with the selection and is-active owns the accent text);
   state-driven (see the cursorKey comment) */
.nav-item.is-cursor {
  background: var(--nt-selected);
  color: var(--nt-ink);
}
.nav-item:focus {
  outline: none;
}
/* Active filter item: faint fill + accent text (accent stops at text level
   and follows the system accent color automatically; no Notes-style block
   fill — the sidebar must not be the loudest element of the window, accent
   fills are forbidden) */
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
.nav-item.is-active .nav-count:not(.nav-badge) {
  color: var(--nt-accent);
}
/* Live count badge (the Running entry while anything runs): solid accent
   fill with a centered numeral — the sidebar's one solid badge. The accent
   is the sidebar's only highlight color (status colors stay out of
   navigation). The badge owns its colors in every state — selection and
   window blur recolor text counts only; state changes land instantly like
   the rest of the sidebar */
.nav-count.nav-badge {
  display: inline-flex;
  min-width: 16px;
  height: 16px;
  align-items: center;
  justify-content: center;
  padding: 0 4px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  background: var(--nt-accent);
  color: var(--nt-on-accent);
}
/* Live Running entry: the play icon takes the accent while anything runs;
   selected and window-blurred it dims with the selection like every other
   selected icon */
.nav-item.is-live .nav-icon {
  color: var(--nt-accent);
}

/* Window unfocused: selected items (active/cursor) dim overall — lighter
   fill, accent withdrawn; state changes land instantly (native sidebar
   habit, no transitions) */
.nav-blurred .nav-item.is-active,
.nav-blurred .nav-item.is-cursor {
  background: var(--nt-fill);
  color: var(--nt-ink-secondary);
}
.nav-blurred .nav-item.is-active .nav-icon {
  color: var(--nt-ink-muted);
}
.nav-blurred .nav-item.is-active .nav-count:not(.nav-badge) {
  color: var(--nt-ink-muted);
}
</style>
