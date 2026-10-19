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
  /** Detail mode: the header shows a back button and the title block swaps
   *  in the item name (the TitleBar detail state keeps only record-level
   *  management: pin (tools domain) + the ⋯ menu; high-frequency
   *  object-level actions live in the detail header action row) */
  detailTitle?: string | null
  /** Project detail tabs (Info/Logs live in the TitleBar; the header keeps
   *  only object-level actions; controlled — state owned by App, same
   *  source as ServiceDetail's tab prop) */
  detailTab?: "info" | "logs" | null
  /** Detail project's current status (the branch condition between project and tool detail states) */
  detailStatus?: ServiceStatus | null
  /** Whether any projects exist (the more menu is disabled when none) */
  hasProjects: boolean
  /** All projects running (the more menu picks between Stop all / Start all based on this) */
  allRunning?: boolean
  /** Gallery view form: card grid / list rows */
  viewForm: "card" | "list"
  /** Batch start/stop in flight: the action area shows a spinner */
  batching?: boolean
  /** Batch progress: per-item announcements like "starting 2/5" */
  batchProgress?: { done: number; total: number; verb: "start" | "stop" } | null
  /** Content domain context: projects hides "check all updates" and shows
      "＋"; tools gets the list-domain action (⟳ check all updates) */
  contextDomain?: ContextDomain
  /** CLI latest-version check in flight (spinner on the tools ⟳ button; cleared when the event flows back) */
  cliChecking?: boolean
  /** CLI tool detail context (tools-domain detail state; feeds only the ⋯
   *  menu and the pin button): high-frequency actions (update/check) live
   *  in the header action row; Finder is tucked into the ⋯ menu
   *  (low-frequency in the tools domain), leaving only the conditions for
   *  low-frequency/destructive items here */
  cliDetail?: {
    name: string
    ignored: boolean
    pinned: boolean
    /** Has a binary path → "Open in Terminal" is available (pending stubs have no path) */
    canTerminal: boolean
    /** Has a binary path → "Reveal in Finder" is available (Finder is
     *  low-frequency in the tools domain, so it's kept in the ⋯ menu rather
     *  than the action row) */
    canReveal: boolean
    /** Registry/repo page openable → "Registry page" is available */
    canRegistry: boolean
    /** Source supports uninstall → the ⋯ menu shows "Uninstall…" (step two of the two-step confirmation is the page's confirm dialog) */
    canUninstall: boolean
    /** Standalone tool is removable (Standalone/Unknown with no package
     *  semantics — mirrors the engine-side eligibility) → the ⋯ menu shows
     *  "Remove Tool…" (Trash semantics, two-step confirmation like
     *  uninstall) */
    canRemove: boolean
    /** Agent mark state: none → "Mark as Agent"; auto (auto-detected) →
     *  "Mark as regular tool"; manual → "Restore auto-detection" */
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
  /** Project detail ⋯: open the project working directory in the default terminal */
  openDetailTerminal: []
  /** Project detail ⋯: reveal in Finder (in the menu rather than the header action row) */
  revealDetail: []
  deleteDetail: []
  /** Project detail tab switch (Info/Logs) */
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
  /** Segmented-control domain switch (projects / tools) */
  switchDomain: [domain: ContextDomain]
}>()

/** Content domains (the segmented control's order = DOM order) */
export type ContextDomain = "projects" | "tools"
const DOMAINS: readonly ContextDomain[] = ["projects", "tools"] as const

/** Segmented control ←/→ keyboard model (macOS convention): arrows move
 *  between segments and activate (clamped, no wrap-around). Focus follows
 *  to the target segment button (segment buttons stay in the DOM, no
 *  render wait needed) */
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

// ---------- Native menus (macOS NSMenu: system rendering, vibrancy, keyboard navigation for free) ----------

/** Button anchor: the menu appears 8px below the button, left edge aligned
 *  with the button's left −8px (matching Notes). muda's coordinate frame is
 *  the WebView view's top-left corner (it converts the y flip and screen
 *  clamping internally), so page CSS coordinates work directly — never add
 *  the window's screen position on top (it would offset everything by one
 *  origin). AppKit clamps automatically when overflowing the right screen
 *  edge; no need to compute the flip ourselves. */
function anchorFor(e: MouseEvent) {
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
  return new LogicalPosition(rect.left - 8, rect.bottom + 8)
}

/** ＋ New: blank form / open existing project (same auto-detect pipeline as drag-and-drop) */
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

/** ⋯ More: domain-aware. Projects = view/settings/batch start-stop (all
 *  running → Stop all); tools = view/settings/rescan — batch start-stop is
 *  project semantics, the list domain has no notion of "start" (an
 *  acceptance round once caught "Start all" in the tools menu). The view
 *  item's shortcut labels the target view per the current form (⌘1 gallery
 *  / ⌘2 list) */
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

/** Tool detail ⋯ More: high-frequency object-level actions (update/check)
 *  live in the header action row; the menu collects only
 *  low-frequency/destructive/state-dependent items — open in terminal /
 *  reveal in Finder (low-frequency triage actions in the tools domain, kept
 *  in the menu rather than the action row — the mirror of the projects
 *  domain) / registry page / ignore update checks (↔ unignore) / Agent
 *  mark (one item per state) / Uninstall… / Remove Tool… (standalone
 *  tools, Trash semantics; both destructive actions use two-step
 *  confirmation — the intent here is step one, the page pops the confirm
 *  dialog; path copying goes through mouse selection and has no menu item —
 *  one-click copy was retired globally). The Agent mark item is chosen
 *  conditionally by the entry's current state: same write path as the list
 *  context menu */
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
  // Agent mark (cli-user.json kind; the final override over scan detection)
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
  // Standalone tool removal: a destructive action mutually exclusive with
  // uninstall (the eligibility conditions are naturally disjoint —
  // uninstallable = has a package-backed source; removable = Standalone/
  // Unknown with no package semantics), placed last; step two of the
  // two-step confirmation is the page's confirm dialog. Red text isn't
  // supported by the native NSMenu (tauri Menu API) — plain text like the
  // projects domain's "Delete…", with the danger carried by the
  // confirmation dialog
  if (d?.canRemove) {
    items.push({ type: "separator" }, { type: "item", id: "remove", label: t("cli.removeMenu") })
  }
  await popupNativeMenu(
    items,
    (id) => {
      // The callback signature is a wide string; narrow it to the emit union type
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

/** Project detail ⋯ More: the menu collects low-frequency/destructive items —
 *  open in terminal / reveal in Finder / edit config / Delete… (path
 *  copying goes through mouse selection and has no menu item, symmetric
 *  with the tools domain — UI-RULES §3.1) */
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

/** Return focus after a toolbar button click: in WKWebView a mouse click
 *  leaves focus on the button; once an overlay/window takes it away and Esc
 *  (the keyboard path) gives it back, :focus-visible misjudges the origin
 *  as keyboard and hangs a blue focus ring on the mouse-clicked button.
 *  e.detail=0 marks the synthetic click from keyboard Enter — that's the
 *  genuine keyboard origin and must not be stolen (same pitfall as
 *  ProjectListRow.runAction) */
function onToolbarClick(e: MouseEvent) {
  if (e.detail === 0) return
  ;(e.target as HTMLElement).closest("button")?.blur()
}

// Search box: clear button + Esc to empty; ⌘F focuses it from App via focusSearch
const searchInput = ref<HTMLInputElement | null>(null)

function clearSearch() {
  search.value = ""
  searchInput.value?.focus()
}

defineExpose({
  focusSearch: () => searchInput.value?.focus(),
})

// Search box blur fallback: the toolbar is a data-tauri-drag-region, clicks
// are taken over by the native layer for window dragging, and the webview's
// default blur is swallowed — a capture-phase global pointerdown blurs
// proactively when the click lands outside the search container.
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
  <!-- The full-width toolbar is lifted into one VT layer (both states share
       height and background). Iron rule: elements that switch between the
       two states must land instantly, carrying no CSS/Vue transitions —
       during a View Transition the real DOM is covered by snapshots, in-flight
       transitions are invisible, and they also make the new snapshot capture
       the transition's start state, causing a hard cut at the reveal (the
       root cause of the pop). All animation belongs to the snapshots.
       Note: view-transition-name makes this container its own stacking
       context; it must carry its own z-order (relative z-40). -->
  <div class="vt-header relative z-40">
    <!-- Full-width toolbar row (project-list.html): traffic lights hang at
         the top left (16..68, pl-80 yields), the sidebar toggle right after;
         (detail state) the back button; right-side actions/search stay put -->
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
      <!-- Toolbar region model: in gallery state the only Tab stop is the
           search box (⌘F lands there too); the other buttons are
           tabindex=-1 (clicks still work) — Tab switches regions, never
           enters elements -->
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

      <!-- Fixed back-button slot (w-7 = icon-btn width): the detail state
           shows the back button, the gallery state leaves it empty — the
           segmented control and right-side actions never jump with state -->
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

      <!-- Domain-switch segmented control (permanent left area; in detail
           state it can still switch domains directly: switching away closes
           the detail). Icon semantics match the sidebar (Folder=projects,
           Wrench=tools); the active segment floats on white, and the thumb
           translates on switch (global easing --ease-smooth, offset =
           segment index ×30px). Hints follow the toolbar convention via
           :title (with ⌘P/⌘T shortcut hints, mirroring App's global
           keydown). Keyboard model (macOS segmented-control convention):
           Tab enters the group, ←/→ moves and activates — this is the only
           keyboard entry into the tools domain -->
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

      <!-- Batch start/stop in flight: visible progress feedback (spinner + per-item count) -->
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

      <!-- Project detail state: Info/Logs tabs live in the TitleBar
           (matching the prototype's toolbar placement — the header keeps
           only object-level actions) + ⋯ (Finder/terminal/edit/delete…).
           The tabs reuse SegGroup (tablist mode): the thumb animation and
           keyboard model speak the same language as every segmented control
           (hand-drawn buttons had no thumb and switching tabs was a hard
           cut). The cliDetail state has no tabs, just ⋯, via the branch
           below -->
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

      <!-- Tool detail state: record-level management = pin outlined + ⋯
           (terminal/registry/ignore/Agent mark/uninstall…); update/check/
           Finder have moved to the header action row -->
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

      <!-- Gallery state: ＋ new / ··· more (view/settings/batch start-stop
           tucked into the menu); tools-domain context: ＋ yields to "check
           all updates" (an explicit networked entry) -->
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

        <!-- Search (gallery state): recessed gray track when unfocused,
             lifts to white + accent halo on focus (same language as
             .field-input's focus state: the border goes transparent to
             avoid double lines) -->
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
          <!-- Clear button: appears when there's input, no dead ends; not a Tab stop (region model, clicks still work) -->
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
