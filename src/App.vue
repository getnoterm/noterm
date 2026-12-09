<script setup lang="ts">
import { FolderOpen, Rocket } from "@lucide/vue"
import { listen } from "@tauri-apps/api/event"
import { getCurrentWebview } from "@tauri-apps/api/webview"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { ask, open } from "@tauri-apps/plugin-dialog"
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue"
import AddProjectDialog, { type AddProjectForm } from "@/components/AddProjectDialog.vue"
// biome-ignore lint/style/useImportType: runtime component reference used by the template — Biome cannot see .vue template usage; converting this to a type import would make <CliToolsPane> silently render as empty (known pitfall, see AGENTS.md)
import CliToolsPane from "@/components/CliToolsPane.vue"
import ProjectCard from "@/components/ProjectCard.vue"
import ProjectListRow from "@/components/ProjectListRow.vue"
import ProjectSidebar, { type SidebarFilter } from "@/components/ProjectSidebar.vue"
import ServiceDetail from "@/components/ServiceDetail.vue"
import SubprojectPicker from "@/components/SubprojectPicker.vue"
import type { ContextDomain } from "@/components/TitleBar.vue"
import TitleBar from "@/components/TitleBar.vue"
import ToastHost from "@/components/ToastHost.vue"
import { CLI_SOURCE_GROUP_ORDER, cliSourceMeta } from "@/lib/cliSources"
import { api } from "@/lib/commands"
import { validateForm } from "@/lib/form"
import { initI18n, locale, t, tError } from "@/lib/i18n"
import { type NativeMenuEntry, popupNativeMenu } from "@/lib/nativeMenu"
import { openExternal, revealInFinder } from "@/lib/opener"
import type { ProjectConfig, ServiceSnapshot, SubprojectCandidate } from "@/lib/types"
import { useGallerySelection } from "@/lib/useGallerySelection"
import { isEditableTarget } from "@/lib/utils"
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

/** Content domain: project gallery / CLI tools list (Agent semantics live in the
 *  tools domain: sidebar directory grouping + reverse index from tool detail) */
const domain = ref<ContextDomain>("projects")
const toolsFilter = ref("all")
const cliPaneRef = ref<InstanceType<typeof CliToolsPane> | null>(null)

/** Dual channels for action results: the log panel keeps full history, toasts make them visible without opening the logs */
function notify(level: LogLevel, msg: string) {
  systemLog(logs, level, msg)
  toasts.push(msg, level === "error" ? "error" : "info")
}

const search = ref("")
const showAddDialog = ref(false)
/** Edit mode: when non-null the dialog is prefilled with this project's config and submits via update instead of add */
const editingSnapshot = ref<ServiceSnapshot | null>(null)
/** Template prefill: a config without an id (the dialog keeps "add" semantics, values are merely prefilled) */
const dialogTemplate = ref<ProjectConfig | null>(null)
/** Container-directory picker: when the root is not runnable but has subprojects, pick a subproject first, then enter the create form */
const subPick = ref<{ baseDir: string; candidates: SubprojectCandidate[] } | null>(null)
/** Window focus state: selected-row highlights dim automatically while unfocused (Finder/Mail convention) */
const windowFocused = ref(true)
/** Command detection source (the "open existing project" flow); drives the "detected via xx" annotation in the dialog */
const commandSource = ref<string | null>(null)
const dialogSubmitting = ref(false)
const dialogError = ref<string | null>(null)
const activeId = ref<string | null>(null)
/** Card currently running a View Transition morph (the detail page and the list card share the anchor name) */
const transitioningId = ref<string | null>(null)
/** Opens the standalone settings window (settings.html, single instance brought to front; shared by ⌘, and the toolbar entry) */
function openSettings() {
  api.openSettings().catch(() => {})
}

/** Sidebar open/close: persisted preference, expanded by default */
const sidebarOpen = ref(
  (() => {
    try {
      return localStorage.getItem("noterm.sidebar") !== "hidden"
    } catch {
      return true
    }
  })(),
)

/** CLI tool detail context (reported by CliToolsPane; mirrors the project detail
 *  state: the sidebar yields to the fullscreen overlay). Reduced to the minimal
 *  set needed by the ⋯ menu / pin button; the pane clears it to null on unmount,
 *  no manual reset required */
const cliDetail = ref<{
  name: string
  ignored: boolean
  pinned: boolean
  canTerminal: boolean
  /** Has a binary path → ⋯ menu "Reveal in Finder" (low-frequency in the tools
   *  domain so it lives in the menu; the projects domain symmetrically keeps it
   *  in the action row) */
  canReveal: boolean
  canRegistry: boolean
  canUninstall: boolean
  /** Standalone tool is removable (Standalone/Unknown with no package semantics) → ⋯ menu "Remove Tool…" */
  canRemove: boolean
  /** Agent mark state (the TitleBar ⋯ menu shows one of the three kind items based on it) */
  agentState: "none" | "auto" | "manual"
} | null>(null)

/** Detail state of either domain: the sidebar yields and the gallery context exits (project detail = activeSnapshot) */
const sidebarVisible = computed(
  () => sidebarOpen.value && !activeSnapshot.value && !cliDetail.value,
)

/** Tools-domain list selection count (reported by CliToolsPane; mirrors the
 *  projects domain's "n selected" in the status bar; the pane resets it to 0 on
 *  unmount) */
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
    /* storage unavailable */
  }
}

/** Sidebar width: drag the right edge to resize, default/min 240, max 320; persisted; double-click the handle to reset */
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
      /* storage unavailable */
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
      /* storage unavailable */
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
    /* storage unavailable */
  }
}

const TEMPLATE_COMMANDS = ["npm run dev", "python3 -m http.server", "cargo run"]

const errorCount = computed(
  () => projects.snapshots.filter((s) => s.state.status === "error").length,
)

/** All projects running (the more menu picks between Start all / Stop all based on this) */
const allRunning = computed(
  () =>
    projects.snapshots.length > 0 && projects.snapshots.every((s) => s.state.status === "running"),
)

/** Sidebar filter: all / status / tag / stack (stacked on top of search filtering) */
const sidebarFilter = ref<SidebarFilter>({ group: "all", value: "all" })
const ALL_FILTER: SidebarFilter = { group: "all", value: "all" }
const runningActive = computed(
  () => sidebarFilter.value.group === "status" && sidebarFilter.value.value === "running",
)

/** Tag group counts (trailing numbers in the sidebar) */
const tagCounts = computed(() => {
  const map = new Map<string, number>()
  for (const s of projects.snapshots) {
    for (const tag of s.config.tags ?? []) map.set(tag, (map.get(tag) ?? 0) + 1)
  }
  return [...map.entries()]
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => a.name.localeCompare(b.name))
})

/** Stack group counts (engine-detected stacks expanded; a project with multiple stacks counts in each group) */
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

/** Errors-only view (toggled by the status bar "n failed to start" pill; click a
 *  sidebar entry or the pill again to exit). No click-to-sort (low-frequency,
 *  low-value); row order = registration order, drag reordering deferred */
const errorsOnly = ref(false)

/** Leave the Running view for all projects (the empty-state exit) */
function exitRunning() {
  sidebarFilter.value = ALL_FILTER
}

/** A project is never both running and failed: errors-only turned on
 *  from under the Running view would only produce an empty list */
function toggleErrorsOnly() {
  errorsOnly.value = !errorsOnly.value
  if (errorsOnly.value && runningActive.value) sidebarFilter.value = ALL_FILTER
}

/** CLI source groups (candidate order and labels come from the authoritative table in cliSources.ts; counts come from the engine snapshot) */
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

/** Sidebar tools entry click: switch domain + apply filter (clicking a projects
 *  entry falls back to projects inside handleSidebarSelect). Domain switching
 *  goes through onSwitchDomain to close detail uniformly (in detail state the
 *  sidebar navigation is the persistent exit) */
function handleSidebarToolsSelect(value: string) {
  onSwitchDomain("tools")
  toolsFilter.value = value
}

/** Sidebar domain switching: only swaps the domain, each keeps its last filter;
 *  in detail state the domain switch closes detail first (detail is fullscreen,
 *  the two domains' content cannot stack). Tool detail open while switching to
 *  the projects domain: cleared by pane unmount (onUnmounted reports null), no
 *  explicit close needed */
function onSwitchDomain(d: ContextDomain) {
  if (domain.value === d) return
  // Project detail open: close it first when switching to the tools domain
  if (activeSnapshot.value && d !== "projects") void closeDetail()
  domain.value = d
}

function onCheckCliUpdates() {
  cliPaneRef.value?.checkAll()
}

// ---------- Cross-domain jumps (the two consumer directions of the Tools×Projects dependency index) ----------
// Discipline: go through App orchestration (the sole owner of domain switching
// and detail open/close) and land instantly — the origin domain's morph anchor
// is not on screen (neither the tool card nor the project card is visible);
// introduce no new morph names (VT iron rule).

/** Tool detail "used by project" row → project detail: the pane unmounts as
 *  activeSnapshot lands (onUnmounted clears the detail context) and the project
 *  detail opens directly; transitioningId is pre-attached so the gallery card
 *  carries the anchor for the subsequent Esc/back (the same return shape as the
 *  regular openDetail). Resolve by stable id (same-named projects don't
 *  cross-jump, renames don't break the link); legacy records missing an id fall
 *  back to name matching */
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

/** Project detail "local tools" row → tool detail: close the project detail
 *  first (clearing activeId lets CliToolsPane mount), then go straight to the
 *  target detail once the pane is in the DOM (openToolDetailDirect skips the
 *  morph — the card anchor is not on screen) */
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
  } else if (sidebarFilter.value.group === "status") {
    // Same predicate as the store's runningCount: the sidebar badge, the
    // status bar count and this filter must always agree
    list = list.filter((s) => s.state.status === "running" || s.state.status === "starting")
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

/** Screen reader announcement: report the current scope and row count after filter/errors-only changes */
const liveAnnouncement = computed(() => {
  const scope = errorsOnly.value
    ? t("list.errorsOnlyHint")
    : sidebarFilter.value.group === "tag"
      ? `#${sidebarFilter.value.value}`
      : sidebarFilter.value.group === "stack"
        ? sidebarFilter.value.value
        : runningActive.value
          ? t("sidebar.running")
          : t("title.allProjects")
  return `${scope} · ${filteredSnapshots.value.length}`
})

const activeSnapshot = computed(
  () => projects.snapshots.find((s) => s.config.id === activeId.value) ?? null,
)

/** Sidebar click: in detail state it equals "back to gallery + apply filter" (the sidebar is persistent navigation) */
function handleSidebarSelect(filter: SidebarFilter) {
  domain.value = "projects"
  sidebarFilter.value = filter
  errorsOnly.value = false
  if (activeId.value) void closeDetail()
}

// View Transitions orchestration: the anchor must be stamped onto the clicked
// card before startViewTransition — the browser captures the old snapshot first
// and runs the callback after; without the anchor in the old snapshot there is
// no morph origin. nextTick ensures the anchor class is actually written to the
// DOM before the transition starts; clean up after the animation finishes,
// otherwise a leftover anchor makes the next morph fly from the wrong card.
async function openDetail(id: string, tab: "info" | "logs" = "info") {
  // Tab reset: a newly opened detail lands on the info tab by default (the
  // previous project's log context is not carried over); the "Logs" context
  // menu entry can request the logs tab directly
  detailTab.value = tab
  // Entering detail leaves the list context: clear multi-selection; the
  // keyboard cursor stays on the row just opened — after returning to the
  // gallery, Tab re-entry and aria-activedescendant point at the row the user
  // last viewed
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
      // Success adds no toast: the dialog closing + the card changing is the result; the action history goes to the system log
      systemLog(logs, "info", t("app.logUpdated", { name: result.input.name }))
    } else {
      await projects.add(result.input)
      systemLog(logs, "info", t("app.logAdded", { name: result.input.name }))
    }
    showAddDialog.value = false
    editingSnapshot.value = null
    // After a successful submit, never return to the subproject picker; only cancel/closing the form keeps it (so another subproject can be picked)
    subPick.value = null
  } catch (e) {
    // Keep the raw error's technical detail, but prefix it with a human-readable phrase
    dialogError.value = t("app.actionFailed", { action: verb, error: tError(e) })
  } finally {
    dialogSubmitting.value = false
  }
}

/** Unified entry to the edit dialog: shared by the detail page button and the card context menu */
function openEditDialogFor(snapshot: ServiceSnapshot) {
  dialogError.value = null
  editingSnapshot.value = snapshot
  showAddDialog.value = true
}

// ---------- Multi-select & keyboard navigation (Finder conventions: Cmd/Shift click, arrows to move, Enter to open) ----------
// The multi-select state machine is pure logic, extracted into useGallerySelection for unit testing; row order = the current filter result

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

/** Native delete confirmation (warning Alert; the danger semantics are carried by the confirmation dialog) */
async function confirmDelete(label: string) {
  return ask(t("dialog.deleteAsk", { name: label }), {
    title: t("ctx.delete"),
    kind: "warning",
    okLabel: t("common.delete"),
    cancelLabel: t("common.cancel"),
  })
}

/** Delete the selected item(s); clear the selection on success.
 *  Success feedback is in place: the row disappearing is the result (history
 *  goes to the system log); failures keep a toast — the row is still there but
 *  the reason is invisible, and the aggregated message for partial multi-select
 *  failures has real value */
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
      notify("error", t("app.logRemoveFailed", { error: tError(e) }))
    }
  }
  clearSelection()
  systemLog(logs, "info", t("app.logRemoved"))
}

// ---------- Card context menu (native menu: system rendering and interaction) ----------

/** Native-menu item builder shared by the card and detail context menus */
function menuItem(id: string, label: string, disabled = false): NativeMenuEntry {
  return { type: "item", id, label, disabled }
}

/** Context-menu delete confirmation (distinct from the detail-page delete; applies to list cards) */
/** Native menu grouping: actions / editing / Delete in its own group.
 *  Danger is not signaled by color; Delete pops a confirmation dialog on click */
async function showProjectContextMenu(snapshot: ServiceSnapshot) {
  // Context-click an unselected row: reset the selection to that row (Finder convention)
  if (!isSelected(snapshot.config.id)) {
    selectSingle(snapshot.config.id)
  }
  // Multi-select swaps in a different menu: keep only operations valid for every selected project; Copy path merges rows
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
  await popupNativeMenu(
    [
      running ? menuItem("stop", t("common.stop")) : menuItem("start", t("common.start")),
      menuItem("restart", t("common.restart")),
      menuItem("open", t("ctx.openUrl"), !snapshot.config.url),
      menuItem("logs", t("ctx.logs")),
      menuItem("terminal", t("common.openInTerminal")),
      menuItem("reveal", t("detail.tipReveal")),
      { type: "separator" },
      menuItem("edit", t("detail.tipEdit")),
      menuItem("copy", t("ctx.copyPath")),
      { type: "separator" },
      menuItem("delete", t("ctx.delete")),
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
  reveal: () => t("detail.tipReveal"),
  copy: () => t("ctx.copyPath"),
}

async function handleCtxSelect(key: string, s: ServiceSnapshot) {
  // Multi-select: start/stop/delete apply to all selected; copy merges the paths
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
      case "reveal":
        await revealInFinder(s.config.path)
        break
      case "edit":
        openEditDialogFor(s)
        break
      case "copy":
        // The menu click is itself the confirmation: copy silently, native apps
        // give no feedback by convention; in multi-select, join with newlines in
        // selection order (Finder's standard behavior for copying multiple paths)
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
    // Start/stop/open failure: the card's own state (error + attribution) is the
    // in-place feedback, keep it to the project log; copy-path failure: the
    // menu is closed and there is no surface left, toast is the only visible channel
    logs.push(id, "error", String(e))
    if (key === "copy" || key === "terminal" || key === "reveal") {
      toasts.push(
        t("app.actionFailed", { action: ctxActionLabels[key]?.() ?? key, error: tError(e) }),
        "error",
      )
    }
  }
}

// ---------- Detail-page context menu (aggregates the header action row + ⋯ menu) ----------

/** Right-click on the detail surface: one menu exposing every action the
 *  page offers. Item visibility and enablement mirror the header action
 *  row's state model exactly (open only when an access entry exists and
 *  enabled only while running; start shown (disabled) while starting;
 *  stop/restart only while running) — the menu must never offer an action
 *  the page itself doesn't. Dispatch reuses handleCtxSelect; in the detail
 *  view multi-select is empty, so actions apply to the active project
 *  alone. */
async function showDetailContextMenu() {
  const s = activeSnapshot.value
  if (!s) return
  const isRunning = s.state.status === "running"
  const isStarting = s.state.status === "starting"
  const openable = !!s.config.url && !s.config.no_ui
  const items: NativeMenuEntry[] = []
  if (openable) items.push(menuItem("open", t("ctx.openUrl"), !isRunning))
  items.push(
    isRunning
      ? menuItem("stop", t("common.stop"))
      : menuItem("start", t("common.start"), isStarting),
  )
  if (isRunning) items.push(menuItem("restart", t("common.restart")))
  items.push(
    menuItem("logs", t("ctx.logs")),
    { type: "separator" },
    menuItem("terminal", t("common.openInTerminal")),
    menuItem("reveal", t("detail.tipReveal")),
    { type: "separator" },
    menuItem("edit", t("detail.tipEdit")),
    { type: "separator" },
    menuItem("delete", t("ctx.delete")),
  )
  await popupNativeMenu(items, (key) => void handleCtxSelect(key, s))
}

// ---------- Drag / start / batch ----------

/** Gallery view form (card/list): persisted preference, card by default (switched via the "More" menu per macOS convention) */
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
    /* storage unavailable */
  }
}

/** Detail tab (info/logs): state owned by App — the TitleBar tab strip and the detail page share it */
const detailTab = ref<"info" | "logs">("info")

/** Start/stop/restart from the detail header action row (emitted by
 *  ServiceDetail and executed here uniformly): failures go to the project log —
 *  the detail page's status badge + error row (plain-language attribution) is
 *  the in-place feedback, the same policy as the card/list-row inline buttons */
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

/** Project detail ⋯: open the project working directory in the default terminal (TitleBar menu entry) */
async function openDetailTerminal() {
  const snapshot = activeSnapshot.value
  const path = snapshot?.config.path
  if (!path) return
  try {
    await api.terminalOpen(path)
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

/** Project detail "Reveal in Finder" (lives in the header action row; failure
 *  attribution goes to the project log — Finder appearing is the success
 *  feedback, no toast) */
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

/** Detail page delete: native confirmation (warning), remove on confirm.
 *  Success is in place (detail closing is the result, history goes to the system
 *  log); failure keeps a toast, same as list deletion */
async function requestDeleteDetail() {
  const snapshot = activeSnapshot.value
  if (!snapshot) return
  if (await confirmDelete(snapshot.config.name)) {
    try {
      await projects.remove(snapshot.config.id)
      closeDetail()
      systemLog(logs, "info", t("app.logRemoved"))
    } catch (e) {
      notify("error", t("app.logRemoveFailed", { error: tError(e) }))
    }
  }
}

onMounted(async () => {
  // Locale reconciliation (the Rust-persisted value is authoritative) doesn't block mounting: on divergence the reactive flip is enough
  void initI18n()
  await Promise.all([projects.init(), logs.init(), clitools.init()])
  // Startup backfill: pull each project's persisted log history into memory (the engine already loaded it into its ring buffer from the log files)
  await logs.loadRecent(projects.snapshots.map((s) => s.config.id))
  // Intercept the WebView default context menu (a browser menu in dev):
  // elements with custom handlers .prevent themselves; this catches the
  // remaining blank areas; inputs are let through (keep the system
  // copy/paste menu)
  document.addEventListener("contextmenu", (e) => {
    if (isEditableTarget(e.target)) return
    e.preventDefault()
  })
  // Clicking blank space clears multi-selection: only blank areas of the content
  // region (the gallery) clear; the UI skeleton — sidebar/toolbar/status bar —
  // and interiors of cards/buttons/dialogs never trigger it — skeleton areas
  // keep the selection, shown dimmed (same semantics as clicking the sidebar)
  document.addEventListener("click", (e) => {
    // The press cycle ends with click: release the anti-flash dimming (applies
    // in the same frame as the clearing below, no intermediate frame)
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
    // Do not finalize focus here: blank-area mousedown is left unprevented, so
    // during the press focus naturally lands in the gallery container (nearest
    // focusable ancestor) — blurring an out-of-region focus here once dropped
    // focus back to body and killed the region keyboard (⌘A swallowed by the
    // native menu), a pit we hit before
  })
  // Region activation state: the most recent interaction location decides (the
  // galleryFocused flag; only three write sites — the pointerdown landing here,
  // the focusin landing, and gallery keydown arrival, see the comment at its
  // declaration). A pure derivation of focus-within ∥ press landing cannot be
  // used: a WebKit click on an unfocused skeleton (blank toolbar) may not move
  // focus, leaving a stale true focus signal, and OR-ing the two misreads a
  // toolbar click as still inside the region (verified in practice)
  document.addEventListener("pointerdown", (e) => {
    const el = e.target as HTMLElement | null
    const inRegion = !!el?.closest("[data-gallery-region]")
    galleryFocused.value = inRegion
    if (inRegion) {
      // Record the source for any in-region press (row/blank/right-click
      // alike): when the browser then focuses the container, focusin uses this
      // to skip "first-item placement" (prevents the first card flashing as
      // selected at press). The flag is reset by the window pointerup fallback
      mousePressInRegion = true
    }
    // Anti-flash: while pressing blank space with a selection (a deselecting
    // press), the selection stays dimmed and release clears it via the click
    // listener above. A state class, not mousedown preventDefault — preventing
    // default would also cancel WKWebView's "click restores the keyboard
    // responder", and clicking blank after window re-activation would kill the
    // region keyboard entirely (a pit we hit before). Left button only: during
    // the context menu the selection keeps its color
    pressSuppress.value =
      e.button === 0 && inRegion && isBlankArea(el) && selectedIds.value.length > 0
    // Transparent-window "click doesn't activate" fallback: if the native
    // window isn't focused on the first click (arrow keys still going to
    // another app), activate it explicitly. Depends on acceptFirstMouse in
    // tauri.conf — the first click must be delivered into the webview for this
    // to run at all; when the normal activation path works, setFocus is
    // effectively a no-op
    if (!windowFocused.value) void getCurrentWindow().setFocus()
  })
  // Custom system menu bar items: Rust menu_event → frontend dispatch
  unlistenMenu = await listen<string>("menu-action", (e) => {
    switch (e.payload) {
      case "open-settings":
        openSettings()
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
  // Follow the system "reduce transparency" accessibility setting: the class
  // degrades translucent backgrounds/blur to solid colors while the native side
  // removes vibrancy in sync (see the polling task in lib.rs). Query the
  // initial value before subscribing to changes; a duplicate toggle from an
  // event inside the flip window is idempotent and harmless
  try {
    document.documentElement.classList.toggle("reduce-transparency", await api.reduceTransparency())
  } catch {
    /* non-Tauri environment (unit tests / direct browser open) */
  }
  unlistenReduce = await listen<boolean>("reduce-transparency", (e) => {
    document.documentElement.classList.toggle("reduce-transparency", e.payload)
  })
  // Window focus state: selected-row highlights dim while unfocused
  // (Finder/Mail convention). On re-activation, restore DOM focus: WKWebView
  // may drop DOM focus back to body while the window is inactive; if focus
  // sits on body after re-activation, keys like ⌘A get swallowed by the native
  // menu's Select All and the region keyboard dies entirely — only Tab
  // recovers — so restore the pre-blur focus holder (Finder's first responder
  // semantics). The holder is tracked continuously via focusin: by the time
  // the blur event reaches JS, focus may already be back on body, so
  // capturing at the blur instant would miss
  document.addEventListener("focusin", trackLastFocus)
  unlistenFocus = await getCurrentWindow().onFocusChanged(
    ({ payload: focused }: { payload: boolean }) => {
      windowFocused.value = focused
      if (focused) restoreRegionFocus()
    },
  )
  // Accent color follows the system (read once at startup); light washes used by selected rows derive from it
  const accent = await api.readAccentColor().catch(() => null)
  if (accent) document.documentElement.style.setProperty("--nt-accent", accent)
  // Engine self-check: verifies the full noterm-engine (Rust) → Tauri command → frontend chain
  try {
    const info = await api.engineInfo()
    systemLog(logs, "info", info)
  } catch (e) {
    systemLog(logs, "error", t("app.logEngineCheckFailed", { error: String(e) }))
  }
  // Drag a folder → add project (also responds in detail state: the prefilled dialog overlays the detail instead of being silently ignored)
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
  // Press-end fallback: pointerup resets the source flag (when the press landed
  // in-region but focusin never fired, or the pointer was released outside the
  // region, the next Tab entry must not be misread as a mouse press);
  // pointercancel produces no click, so the anti-flash dimming must be released
  // here explicitly (pointerup leaves it alone — if a render frame slips
  // between pointerup and click, the selection would flash one frame of accent
  // color)
  window.addEventListener("pointerup", resetMousePressFlag)
  window.addEventListener("pointercancel", cancelPressState)
})

function resetMousePressFlag() {
  mousePressInRegion = false
}

/** Press interrupted by the system (no click follows): reset all press-state flags */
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

/** "Open existing project": go straight to the system directory picker; cancel does nothing, a selection prefills the create form */
async function openExistingFolder() {
  const selected = await open({ directory: true, multiple: false, title: t("dialog.pickDir") })
  if (typeof selected !== "string") return
  await prefillFromFolder(selected)
}

/** Shared prefill pipeline after a project folder is chosen: detect the start
 *  command → prefill path and name → return to the create form. When nothing is
 *  detected at the root, descend one level to list subproject candidates for
 *  the user to pick in the form */
async function prefillFromFolder(folder: string) {
  const detected = await api.detectProjectCommand(folder).catch(() => null)
  dialogError.value = null
  editingSnapshot.value = null

  // When the root isn't runnable, show the subproject picker first (list only,
  // don't decide for the user); a selection prefills the create form with the
  // subproject's path/command/source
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

/** Subproject picked in the picker: open the create form as that subproject */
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

// Drag detection: dropping a single project folder goes through the same prefill pipeline as "open existing"
const dragOver = ref(false)
let unlistenDrag: (() => void) | null = null
let unlistenMenu: (() => void) | null = null
let unlistenFocus: (() => void) | null = null
let unlistenReduce: (() => void) | null = null
/** Last valid DOM focus holder (excluding body; restored on re-activation, see the onFocusChanged comment) */
let focusBeforeBlur: HTMLElement | null = null

/** Track DOM focus throughout, feeding two consumers:
 *  - in-region or not → the focus signal of galleryFocused (Tab in/out of the
 *    region, app focus, and window deactivation dropping focus to body all
 *    surface here)
 *  - non-body holders are recorded so window re-activation can restore the
 *    first responder */
function trackLastFocus(e: FocusEvent) {
  const el = e.target
  if (!(el instanceof HTMLElement)) return
  galleryFocused.value = !!el.closest("[data-gallery-region]")
  if (el !== document.body) focusBeforeBlur = el
}

/** DOM focus restoration on window re-activation: do nothing if the webview
 *  kept focus itself (activeElement isn't body); otherwise prefer the pre-blur
 *  holder (falling back to the gallery container if its link broke with a
 *  region remount) — the region keyboard (arrows/⌘A/Space) all assume "focus
 *  is inside the region". The fallback only applies when the gallery is
 *  visible with no overlay open: overlays have their own focus traps, and in
 *  detail state there is no container to land on */
function restoreRegionFocus() {
  const active = document.activeElement
  if (active && active !== document.body) return
  if (focusBeforeBlur?.isConnected) {
    focusBeforeBlur.focus()
    return
  }
  if (activeSnapshot.value || showAddDialog.value || subPick.value !== null) return
  // The two domains' region containers (gallery / tools list) are mounted
  // exclusively; whichever exists is the current domain's keyboard landing
  document.querySelector<HTMLElement>("[data-gallery-region], [data-tools-region]")?.focus()
}

function closeDialog() {
  showAddDialog.value = false
  editingSnapshot.value = null
  dialogTemplate.value = null
  commandSource.value = null
  // subPick is kept: when the form came from the picker, closing returns to the picker for another choice
}

/** Batch action in flight (title bar spinner) */
const batching = ref(false)

/** Batch progress: the title bar reports per item, e.g. "starting 2/5" */
const batchProgress = ref<{ done: number; total: number; verb: "start" | "stop" } | null>(null)

/** Batch result confirmation (stopping everything while services are running first goes through a native confirmation listing them) */
async function requestStopAll() {
  if (projects.runningCount === 0) {
    toasts.push(t("app.noneRunning"))
    return
  }
  // Confirm by name as long as any project is running — one dangerous action,
  // one level of courtesy. Native NSAlert: warning icon = batch stop is reversible
  const ok = await ask(t("app.stopAllConfirmBody", { names: stopAllNames.value }), {
    title: t("app.stopAllConfirmTitle", { n: projects.runningCount }),
    kind: "warning",
    okLabel: t("app.stopAllConfirm"),
    cancelLabel: t("common.cancel"),
  })
  if (ok) {
    void batchAction("stop")
  }
}

const stopAllNames = computed(() =>
  projects.snapshots
    .filter((s) => s.state.status === "running" || s.state.status === "starting")
    .map((s) => s.config.name)
    .join(locale.value === "en" ? ", " : "、"),
)

/** Batch start/stop: run one by one; projects already in the target state are skipped */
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
        /* a single failure doesn't abort the batch */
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

// ---------- Global keyboard shortcuts (⌘F focus search / ⌘N new / ⌘P⌘T switch domain) ----------

/** Tab stops (region model): search box → sidebar → gallery.
 *  The hidden sidebar has an inert fallback; in detail state the search box
 *  isn't rendered and the stops collapse automatically; the tools region
 *  container (data-tools-region) is mounted exclusively with the gallery and
 *  serves as the same stop */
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

// Structural type reference instead of InstanceType<typeof TitleBar>: if
// TitleBar only appeared in type positions in the script, Biome would
// misjudge it as a "type-only import" and suggest import type, breaking
// template resolution
const titleBarRef = ref<{ focusSearch: () => void } | null>(null)
const detailRef = ref<{ focusLogSearch: () => void } | null>(null)

function onGlobalKeydown(e: KeyboardEvent) {
  // Esc returns from detail to the gallery (overlays/menus handle their own Esc first; this takes over only when nothing else is open)
  if (e.key === "Escape") {
    const anyOverlay = showAddDialog.value || subPick.value !== null
    if (!anyOverlay && activeSnapshot.value) {
      e.preventDefault()
      void closeDetail()
    }
    return
  }
  if (!(e.metaKey || e.ctrlKey) && e.key === "Tab" && !e.altKey && !e.defaultPrevented) {
    // WebKit doesn't wrap in-page Tab: Tab at the last stop sends focus out of
    // the WebView (focus vanishes, all three regions lose state); Shift+Tab at
    // the first stop is symmetric — manually wrap to the other end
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
    // Search follows the user: in detail state the most frequent target is log search, in gallery state it's project search
    if (activeSnapshot.value) detailRef.value?.focusLogSearch()
    else titleBarRef.value?.focusSearch()
  } else if (key === "n" && !showAddDialog.value) {
    e.preventDefault()
    openAddDialog()
  } else if (key === "o" && !showAddDialog.value) {
    // ⌘O opens an existing project (same pipeline as the ＋ menu: system directory picker → auto-detect → prefill form)
    e.preventDefault()
    void openExistingFolder()
  } else if ((key === "p" || key === "t") && !e.altKey && !e.shiftKey && !showAddDialog.value) {
    // ⌘P/⌘T domain switch (keyboard mirror of the segmented control; both
    // toolbar segments annotate it in :title). ⌘P print / ⌘T new tab don't
    // apply in WKWebView but default must be prevented (otherwise the system
    // print panel opens). No conflicts with existing shortcuts (frontend
    // ⌘F/⌘N/⌘O, native menu ⌘,/⌃⌘S/⌘1/⌘2); modifiers exclude ⌥/⇧ (reserved
    // for future variants); no switching while an overlay is open (same guard
    // as ⌘N/⌘O — switching domains behind an open settings/new panel looks
    // broken). In detail state the press goes through onSwitchDomain's
    // existing close-detail semantics (detail is fullscreen, the two domains'
    // content cannot stack)
    e.preventDefault()
    onSwitchDomain(key === "p" ? "projects" : "tools")
  }
}
/** Gallery keyboard (Notes-style region model): the container holds the
 *  tabindex; arrows/⌘A/Enter/Delete only take effect while focus is inside the
 *  region; editing text in the search box is unaffected */
function onGalleryKeydown(e: KeyboardEvent) {
  // Keyboard reaching the container = the region holds the keyboard context
  // (a WebKit click on an unfocused skeleton may not move focus, so the press
  // signal is already out of region while the key still lands on the container
  // — setting true here matches reality)
  galleryFocused.value = true
  const ids = filteredSnapshots.value.map((s) => s.config.id)
  if (ids.length === 0) return

  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a") {
    e.preventDefault()
    selectAllRows()
    return
  }
  if (e.metaKey || e.ctrlKey || e.altKey) return

  // Four-way arrows: the card grid wraps by the actual column count; list view is up/down only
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
    // Space: batch start/stop on the selected rows (any running → stop those;
    // otherwise start all) — row buttons are tabindex=-1 and unreachable via
    // Tab, Space is the keyboard-only direct path to start/stop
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

/** Container focus entering during a mouse press skips "first-item placement":
 *  clicking a row gives the container focus first; if we auto-selected here
 *  (the placement logic prepared for keyboard Tab), the first card/row would
 *  flash as selected the instant it's pressed — most visible after opening a
 *  non-first item's detail and returning (the selection was cleared and the
 *  placement logic kicks in again) */
let mousePressInRegion = false

/** Focus landing when the region gains focus (region model):
 *  - focus inside a row (clicking a button on a card): select that row
 *  - container focus produced by a mouse press: only restore the region's
 *    activation, leave the selection alone (selection belongs to the following
 *    click semantics: plain click opens detail / modified click selects)
 *  - Tab into the region (the container itself): with no selection, land on
 *    the arrow cursor's leftover position, otherwise the first item */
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
    mousePressInRegion = false // consumed: this container focus came from a mouse press
    return
  }
  if (selectedIds.value.length > 0) return
  const ids = filteredSnapshots.value.map((s) => s.config.id)
  const id = focusedId.value && ids.includes(focusedId.value) ? focusedId.value : ids[0]
  if (id) {
    selectSingle(id)
  }
}

/** Whether the gallery is the active region (Finder convention — the accent
 *  color of selected highlights persists only while the region holds context;
 *  the selection itself isn't lost, it recovers on re-entry). A single flag:
 *  "the most recent interaction location" decides, with only three factual
 *  write sites — the pointerdown landing, the focusin landing (Tab in/out,
 *  app focus, and window deactivation dropping focus to body all go through
 *  it), and gallery keydown arrival (keyboard landing on the container = the
 *  region holds the keyboard context; a WebKit click on an unfocused skeleton
 *  may not move focus, so keys keep landing on the container afterwards —
 *  setting true is the honest state). Window-level blur is covered separately
 *  by the app-window-blurred dimming. Never add a fourth write site or
 *  special-case branch — multiple write sites patching each other is how the
 *  legacy bugs happened (see the known pitfalls in AGENTS.md) */
const galleryFocused = ref(true)

/** Pressing gallery blank space with a selection: the selection stays dim
 *  during the press and clears on release. Set by pointerdown, reset by
 *  click/pointercancel (CSS rule .is-pressing, same as gallery-unfocused) */
const pressSuppress = ref(false)

/** After a WKWebView click on a row/card (not a button — buttons already
 *  .stop) focus may remain on body, so arrow keys never reach the container
 *  keydown: pull focus back to the container to keep later keys working.
 *  Applies to in-row clicks only — blank clicks don't focus (the focusin
 *  fallback would select the first card, violating "click blank to
 *  deselect"); clearing is left to the document click listener */
function onGalleryClick(e: MouseEvent) {
  const el = e.target as HTMLElement | null
  if (!el?.closest("[data-row-id]")) return
  const region = e.currentTarget as HTMLElement
  if (!region.contains(document.activeElement)) region.focus()
}

/** Whether the press target is blank space (not a row/button/input or other interactive element) */
function isBlankArea(el: HTMLElement | null): boolean {
  return !el?.closest("[data-row-id], button, a, input, textarea, label")
}
</script>

<template>
  <!-- Native structure (archived project-list prototype): full-width 52px toolbar (traffic
       lights + collapse on the left, actions/search on the right) → flat
       sidebar (bg-sidebar + right hairline) + flat content area → bottom
       status bar flush at the bottom -->
  <div class="flex h-full w-full flex-col bg-app-bg" :class="{ 'app-window-blurred': !windowFocused }">
    <TitleBar
      ref="titleBarRef"
      v-model:search="search"
      :detail-title="activeSnapshot?.config.name ?? cliDetail?.name ?? null"
      :detail-status="activeSnapshot?.state.status ?? null"
      :detail-tab="activeSnapshot ? detailTab : null"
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
      @start-all="batchAction('start')"
      @stop-all="requestStopAll"
      @open-settings="openSettings"
      @set-view-form="setViewForm"
      @open-detail-terminal="openDetailTerminal"
      @reveal-detail="revealDetail"
      @set-detail-tab="detailTab = $event"
      @delete-detail="requestDeleteDetail"
    />

    <div class="flex min-h-0 min-w-0 flex-1">
      <!-- Flat sidebar: flush to the window's left edge / toolbar bottom /
           status bar top, collapses to zero width; detail state covers the
           sidebar fullscreen (restored on returning to the gallery); the right
           edge handle resizes (240~320). inert: when collapsed or in detail
           state the container still leaves w-0 DOM behind; without inert the
           Tab stop would sit on the invisible navigation (ghost focus) -->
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
          :running-count="projects.runningCount"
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
        <!-- Resize handle: 6px hot zone on the right edge, accent line on hover/drag, double-click resets -->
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

      <!-- Content column: flat on the window base color -->
      <div class="flex min-h-0 min-w-0 flex-1 flex-col">
        <main class="flex min-h-0 flex-1">
          <!-- Left: gallery / tools list / detail (projects and tools are two peer domains; identity lives in the sidebar) -->
          <template v-if="!activeSnapshot && domain === 'projects'">
            <div class="flex min-h-0 min-w-0 flex-1 flex-col">
              <!-- Empty state: no projects yet. The first-run guide stays
                   minimal — icon + title + primary button + one row of
                   templates (no explainer copy or slogan; templates don't
                   wrap; max-w-sm narrows the title block while the template
                   row spans the full width without wrapping) -->
              <div
                v-if="projects.snapshots.length === 0 && projects.loaded"
                class="flex flex-1 items-center justify-center p-8"
              >
                <div class="flex flex-col items-center text-center">
                  <div class="flex max-w-sm flex-col items-center">
                    <div
                      class="mb-5 flex h-14 w-14 items-center justify-center rounded-[10px] bg-fill-active text-ink-muted"
                    >
                      <Rocket class="h-7 w-7" :stroke-width="1.5" />
                    </div>
                    <div class="mb-6 text-[15px] font-semibold text-ink">
                      {{ t("app.emptyTitle") }}
                    </div>
                    <button type="button" class="btn-primary h-9 px-5" @click="openAddDialog()">
                      {{ t("app.addProject") }}
                    </button>
                  </div>
                  <div class="mt-5 flex items-center justify-center gap-1.5 whitespace-nowrap">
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
                </div>
              </div>

              <!-- Projects exist but search has no results: offer a one-click clear exit, no dead end.
                   The Running view empties live (the last running project stopped): it names
                   itself and offers its own exit -->
              <div v-else-if="filteredSnapshots.length === 0" class="flex flex-1 items-center justify-center p-8">
                <div class="flex flex-col items-center gap-3">
                  <template v-if="!search.trim() && runningActive">
                    <div class="text-[13px] text-ink-secondary">{{ t("app.noRunning") }}</div>
                    <button type="button" class="btn-secondary" @click="exitRunning()">
                      {{ t("app.showAllProjects") }}
                    </button>
                  </template>
                  <template v-else>
                    <div class="text-[13px] text-ink-secondary">
                      {{ t("app.noMatch", { query: search }) }}
                    </div>
                    <button type="button" class="btn-secondary" @click="search = ''">
                      {{ t("app.clearSearch") }}
                    </button>
                  </template>
                </div>
              </div>

              <!-- Project card flow: the column count adapts to the container
                   width (opening/closing the log panel adds/removes columns);
                   the top/bottom fade mask compensates for the hidden
                   scrollbar and hints at scrollability -->
              <!-- The gallery wrapper must be min-h-0: as a column-flex item
                   the default min-height:auto refuses to shrink below content,
                   stretching the scroll container to content height and
                   breaking the height-constraint chain — cards get clipped and
                   the page has nowhere to scroll -->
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
                <!-- Card form: 3 small-tile columns as the baseline, adapting
                     to 1/2/3 columns with container width; horizontal padding
                     matches the top spacing (12px) -->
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
                <!-- List form (archived project-list-view prototype): the header stays out
                     of the scroll area, pinned at the top (doesn't scroll away
                     with the content and escapes the fade mask); the scroll
                     area is a listbox — rows are options,
                     aria-activedescendant follows the keyboard cursor so
                     screen readers can perceive position -->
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

          <!-- CLI tools list (Agent semantics live in this domain: sidebar
               directory grouping + detail reverse index; self-contained
               container: doesn't share selection/focus state with the gallery,
               reports detail context up to TitleBar/sidebar, actions proxy
               back through the ref) -->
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

          <!-- Detail page (View Transitions target): two tabs; high-frequency
               object-level actions (start/stop/restart/open/Finder) sit in the
               header action row (executed and error-attributed here via
               events) -->
          <ServiceDetail
            v-else-if="activeSnapshot"
            ref="detailRef"
            :snapshot="activeSnapshot"
            :tab="detailTab"
            @start="runDetailAction('start')"
            @stop="runDetailAction('stop')"
            @restart="runDetailAction('restart')"
            @update:tab="detailTab = $event"
            @edit="activeSnapshot && openEditDialogFor(activeSnapshot)"
            @menu="showDetailContextMenu"
            @open-tool="onDetailOpenTool"
          />
        </main>
    </div>
    </div>

    <!-- Status bar (DESIGN-SPEC §5): full-width flush at the bottom, counts/status only, no actions; the sidebar and content column both end at its top line -->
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
      <!-- Error count exists only in the projects domain ("failed to start"
           is project semantics; the tools domain has no such state, and the
           errorsOnly filter from clicking it would have no visible effect
           there) -->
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
        @click="toggleErrorsOnly"
      >
        · {{ t("title.errorCount", { n: errorCount }) }}{{ errorsOnly ? ` · ${t("list.showAll")}` : "" }}
      </button>
      <!-- Screen reader announcement region: scope and row count after filter/sort changes -->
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

    <!-- Container-directory subproject picker: a selection enters the create form as that subproject -->
    <SubprojectPicker
      v-if="subPick"
      :candidates="subPick.candidates"
      @close="subPick = null"
      @select="importSubproject"
    />


    <!-- Global action-result feedback -->
    <ToastHost />

    <!-- Drag hover hint layer -->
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
