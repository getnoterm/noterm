<script setup lang="ts">
/**
 * CLI tools inventory view: a self-contained container — grid/list, detail,
 * and the attribution-fix sheet all live here; selection/focus state is not
 * shared with the project gallery (App.vue is a monolith plus the
 * focus-chain pitfalls, so the tools domain must stay its own box; see the
 * architecture design doc).
 *
 * Agent semantics are presented inside the tools domain — tools recognized
 * as Agents get an "installed by this Agent" reverse index in their detail
 * (the query-side view of attribution data), while the sidebar "Agents"
 * group (ProjectSidebar) carries the roster navigation; its entries land on
 * the same detail via openAgentDetail. Both share one card/list/detail
 * anatomy (data-parity anchors align naturally).
 *
 * Status copy and the plain-language principle live in the product design
 * doc §5; attribution display is tiered — the list shows high confidence
 * only, inferred/unknown retreat to the detail page. Card ↔ detail uses
 * View Transitions morphing (same orchestration contract as the project
 * gallery; the anchor class .vt-cli-card is in style.css).
 *
 * v6 detail page mode (archived tools-agents prototype): the dheadrow
 * header puts identity on the left and the action row at top right
 * (object-level high frequency: update/check/Finder, icon + text dual
 * encoding); the fgrid info block (two-column grid, label above value,
 * shared by both domains in style.css); the right rail is 410px = main 4:3
 * (action output / common commands / help-manual collapsible card); the
 * TitleBar detail state keeps only back / domain segments / pin + ⋯
 * (low-frequency / destructive / state-dependent).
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
import { ask } from "@tauri-apps/plugin-dialog"
import { computed, nextTick, onBeforeUnmount, onMounted, onUnmounted, ref, watch } from "vue"
// Runtime template component reference (value import): Biome cannot see
// .vue template usage; once this import gets "optimized" into a type
// import, <CliAttrFixSheet> silently renders as empty (known pitfall in
// AGENTS.md; same deal as App.vue). This line used to carry a biome-ignore;
// the current Biome version no longer flags it (the suppression itself had
// become an unused warning, so it was dropped), but the constraint stands:
// never turn this back into a type import
import CliAttrFixSheet from "@/components/CliAttrFixSheet.vue"
import type { UpdateAllBarModel } from "@/components/UpdateAllBar.vue"
// UpdateAllBar is likewise a runtime template component reference (see the
// value-import discipline above: optimizing <UpdateAllBar> into a type
// import would silently render it empty)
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
  errorReason,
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
  /** Toolbar search term (passed down from the TitleBar global search; filters by name/package/note) */
  search: string
  /** Sidebar filter: all | updatable | ai | src:<tag> */
  filter: string
  /** View form (reuses the TitleBar's global card/list toggle) */
  viewForm: "card" | "list"
}>()

/** TitleBar detail context (as converged after the v6 action re-homing):
 *  object-level high-frequency actions have moved into this component's
 *  page-header action row, and the TitleBar keeps only record-level
 *  management (pin) + the ⋯ menu (low-frequency / destructive /
 *  state-dependent) — this reports only the context the latter needs
 *  (invoked via ref from App.vue). */
const emit = defineEmits<{
  "detail-change": [
    ctx: {
      name: string
      ignored: boolean
      pinned: boolean
      canTerminal: boolean
      /** Has a binary path → the ⋯ menu's "Reveal in Finder" item is
       *  available (a low-frequency action in the tools domain, so it lives
       *  in the menu rather than the action row) */
      canReveal: boolean
      /** Registry/repo page can be opened (availability of the ⋯ menu's "Registry page" item) */
      canRegistry: boolean
      canUninstall: boolean
      /** Standalone tool is removable (condition of the ⋯ menu's "Remove Tool…" item; mirrors engine eligibility) */
      canRemove: boolean
      /** Agent mark state of the detail entry (the TitleBar ⋯ menu shows one
       *  of the three kind actions based on it): manual = a manual mark is
       *  present (→ restore auto detection); auto = an auto-detected Agent
       *  (→ mark as regular tool); none = not an Agent (→ mark as Agent) */
      agentState: "none" | "auto" | "manual"
    } | null,
  ]
  /** Cross-domain jump (Tools×Projects dependency index): clicking a
   *  "used by project" row → App orchestration switches to the projects
   *  domain and opens that project's detail (instant placement, no new
   *  morph names). The payload carries a stable id (jump key) + name
   *  (display); older data may lack the id, in which case App falls back
   *  to resolving by name */
  "open-project": [project: UsedByProject]
  /** List selection count (feeds the App status bar's "n selected", mirroring the projects domain; reports 0 when the pane unmounts) */
  "selection-change": [count: number]
}>()

/** Sources with action support (package semantics + a unified upgrade
 *  channel); other sources get no actions in the UI */
/** Front-end mirror of the action source matrix (source of truth in engine
 *  cli/action.rs): update and uninstall have different support surfaces —
 *  npx cache entries allow update (npx -y pkg@latest refreshes the cache)
 *  but not uninstall (deleting the cache directory is npm cache clean's
 *  territory) */
const UPDATE_SOURCES = new Set(["homebrew", "npm", "pnpm", "bun", "cargo", "npx"])
const UNINSTALL_SOURCES = new Set(["homebrew", "npm", "pnpm", "bun", "cargo"])
const updateSupported = (tool: CliTool) => UPDATE_SOURCES.has(tool.source) && !!tool.package
const actionSupported = (tool: CliTool) => UNINSTALL_SOURCES.has(tool.source) && !!tool.package

/** Standalone-tool removability (front-end mirror of the engine's
 *  action::removable_standalone): Standalone/Unknown without package
 *  semantics (anything a package manager can undo goes through uninstall).
 *  The mirror only drives menu visibility; real eligibility lives in the
 *  engine — out-of-contract requests get bounced by a plain-language
 *  error */
const removableStandalone = (tool: CliTool) =>
  (tool.source === "standalone" || tool.source === "unknown") && !tool.package && !!tool.path

const store = useCliToolsStore()
const toasts = useToastsStore()

// ---------- Selection ----------
const selectedKey = ref<string | null>(null)
const selected = computed<CliEntry | null>(
  () => store.tools.find((e) => e.tool.key === selectedKey.value) ?? null,
)

// ---------- Source metadata (labels/text colors/dot colors all come from the authoritative cliSources.ts table) ----------

// ---------- Status copy and dot colors (status only answers the version question; no time-based state) ----------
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

// ---------- Filtering ----------
/** Sidebar-filtered view list (search excluded — search is a transient
 *  context, and the batch-update set doesn't follow it): updatable = has a
 *  new version; agents = recognized as an Agent; src:<tag> =
 *  source/source group */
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

/** Display list = view list ∩ search hits */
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

// ---------- List multi-select and keyboard navigation (Finder
// conventions, aligned with the project gallery's region model) ----------
// Reuses the useGallerySelection pure state machine (row order = current
// filter result); the tools domain stays self-contained — selection,
// cursor, and region-active state all live inside the pane and share
// nothing with the project gallery. Inline buttons carry tabindex=-1
// (clicks still work); the keyboard path = arrows to move + Enter to open
// the detail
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

/** Region-active state (a single signal, same discipline as the App
 *  gallery's galleryFocused; see the focus-chain pitfalls in AGENTS.md):
 *  only three fact-based write points — document pointerdown landing,
 *  focusin landing, and region keydown arrival; window-level blur is
 *  covered by the ancestor class app-window-blurred graying things via
 *  CSS. Listeners mount/unmount with the pane, present only while the
 *  tools domain is on screen */
const toolsFocused = ref(true)

/** Pressing blank space with a selection: the selection stays gray during
 *  the press and clears on release (prevents a flash of the accent color;
 *  same as the gallery) */
const pressSuppress = ref(false)
/** Container focus entered during a mouse press skips "first-item
 *  placement" (prevents the first card from flashing selected the instant
 *  it is pressed) */
let mousePressInRegion = false

function onDocPointerdown(e: PointerEvent) {
  const el = e.target as HTMLElement | null
  const inRegion = !!el?.closest("[data-tools-region]")
  toolsFocused.value = inRegion
  if (inRegion) mousePressInRegion = true
  // Primary button only: during the context menu the selection keeps its color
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

/** Press interrupted by the system (no click follows): reset all press state */
function cancelPressState() {
  mousePressInRegion = false
  pressSuppress.value = false
}

/** Inventory keyboard handling (region model, same as the gallery): the
 *  pane root holds tabindex; arrows/⌘A/Enter act only while focus is in
 *  this region; in detail state or with an overlay open, the keyboard
 *  context belongs to the latter. Space does nothing (start/stop verbs
 *  have no counterpart in the tools domain); Delete is not bound —
 *  uninstall/remove follow the §3.1 action placement and enter only via
 *  the ⋯ menu / context menu (the two-step confirmation entry is never
 *  bypassed) */
function onToolsKeydown(e: KeyboardEvent) {
  if (selected.value || attrFixOpen.value) return
  // Keyboard reaching the container = the region holds the keyboard context (a WebKit click on a non-focused skeleton may not move focus)
  toolsFocused.value = true
  const keys = filtered.value.map((x) => x.tool.key)
  if (keys.length === 0) return

  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a") {
    e.preventDefault()
    selectAllRows()
    return
  }
  if (e.metaKey || e.ctrlKey || e.altKey) return

  // Four arrow directions: the card grid wraps by actual column count; list view is vertical only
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

/** Focus landing inside the region (region model, same as the gallery):
 *  landing on a row selects it; container focus produced by a mouse press
 *  does not touch the selection (that is left to the following click
 *  semantics); Tab entering with no selection lands on the arrow-key
 *  cursor's leftover position, otherwise the first item */
function onToolsFocusin(e: FocusEvent) {
  if (selected.value || attrFixOpen.value) return
  const row = (e.target as HTMLElement | null)?.closest("[data-row-id]")
  if (row instanceof HTMLElement) {
    const key = row.dataset.rowId
    if (key && !isSelected(key)) selectSingle(key)
    return
  }
  if (mousePressInRegion) {
    mousePressInRegion = false // consume it: this container focus came from a mouse press
    return
  }
  if (listSelectedIds.value.length > 0) return
  const keys = filtered.value.map((x) => x.tool.key)
  const key = listCursorId.value && keys.includes(listCursorId.value) ? listCursorId.value : keys[0]
  if (key) selectSingle(key)
}

/** Click semantics (Finder conventions, same as the project gallery):
 *  Cmd/Ctrl toggles, Shift range-selects, plain click opens the detail */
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

/** Region click: row clicks pull focus back into the region (after a
 *  WKWebView click, focus may stay on body and arrows would never reach
 *  the region keydown — the four pitfalls in AGENTS.md); blank-space
 *  clicks clear the multi-selection — skeleton areas (sidebar/toolbar) do
 *  not go through here (same semantics as the App-level listener: keep
 *  the selection, just gray it) */
function onPaneClick(e: MouseEvent) {
  const el = e.target as HTMLElement | null
  if (!el) return
  // Press wrap-up: release the anti-flash gray-out (blank-space clearing takes effect the same frame)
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

/** Whether the press target is blank space (not a row/button/input or other interactive element) */
function isBlankArea(el: HTMLElement | null): boolean {
  return !el?.closest("[data-row-id], button, a, input, textarea, label")
}

/** Version-suffix wording splits on checkability: has an update source or
 *  a configured check command → "not checked" (checkable but not yet
 *  checked); neither → "unknown" (nothing to check against, ever —
 *  hand-written scripts / binaries with no upstream; avoids "not checked"
 *  implying checkability) */
function latestSuffixKey(entry: CliEntry): MessageKey {
  return entry.checkable || entry.check_cmd ? "cli.notChecked" : "cli.latestUnknown"
}

/** List subline: note and package coexist (`note · package`); the package
 *  is omitted when it equals the command name; a missing entry replaces
 *  the whole line with the plain-language explanation (the warn color
 *  comes from the template layer; the subline stops mentioning the
 *  package — at that moment the user wants to know "why the actions are
 *  gone") */
function listSubline(entry: CliEntry): string {
  if (entry.tool.cli_missing === true) return t("cli.missingNote")
  const pkg =
    entry.tool.package && entry.tool.package !== entry.tool.name ? entry.tool.package : null
  return [entry.note ?? null, pkg].filter(Boolean).join(" · ")
}

/** The package's registry page (null = no unified registry, no link
 *  shown). The four npm-family sources (npm/pnpm/bun/npx) share npmjs;
 *  repo-backed tools get the releases page */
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
  // No package semantics (standalone/unknown source) or no registry: with a repo URL → the releases page
  return repoUrl ? repoUrlToLink(repoUrl) : null
}

/** Repo URL → releases page (github/cnb get a path appended; other hosts fall back to the repo home page) */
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

/** Releases link for the right-rail repo card (derived from the repo only, independent of package semantics — the package card and repo card each link their own) */
const repoLink = computed(() => {
  const r = selected.value?.repo_url
  return r ? repoUrlToLink(r) : null
})

function openRepoLink() {
  const url = repoLink.value
  if (url) void openExternal(url)
}

// ---------- Relative time ----------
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

// ---------- Version history timeline (v6 .tl form: left dot + connector line; row = version + relative time + mark) ----------

/** ISO release time → ms (parse failure returns undefined → relative time stays empty, no guessing) */
function histTimeMs(iso: string): number | undefined {
  const v = Date.parse(iso)
  return Number.isNaN(v) ? undefined : v
}

/** Row mark: the installed version = "current install" (neutral); the top
 *  slot (first timeline row) and ≠ current = "latest" (accent). When the
 *  first row is the current version, mark only "current install" — the
 *  header pill already says "up to date"; don't duplicate two badges */
function histMark(point: VersionPoint, index: number): "current" | "latest" | null {
  const version = selected.value?.tool.version
  if (version && point.version === version) return "current"
  if (index === 0) return "latest"
  return null
}

/** Dot color: latest = accent, current install = running green, the rest
 *  = hairline-strong (the dot recipe of the v6 mockup's .tl) */
function histDot(mark: "current" | "latest" | null): string {
  if (mark === "latest") return "bg-accent"
  if (mark === "current") return "bg-status-running"
  return "bg-hairline-strong"
}

// ---------- Agent semantics (presentation helpers: reverse index, attribution links, recognition facts) ----------

/** Label for the "recognized via" info row (detail info table; rendered
 *  only when agent_confidence has a value — leave the unknown its dignity,
 *  no guessing). manual can only come from a manual mark (the engine
 *  snapshot already merges kind into agent_confidence, so the front end
 *  doesn't re-derive); dependency sniffing is gone, leaving only the
 *  manual/known states */
const AGENT_CONF_LABEL: Record<AgentConfidence, MessageKey> = {
  manual: "cli.agentConfManual",
  known: "cli.agentConfKnown",
}

/** Reverse index: tools attributed to this Agent (AttributionKind=agent
 *  and the reported name word-boundary-matches the Agent name, see
 *  lib/agentMatch.ts — the reported name is a free-form string the Agent
 *  fills in, so mismatches are caught by human eyes). Presented in the
 *  detail when the selected tool is recognized as an Agent */
const installedByAgent = computed(() => {
  const s = selected.value
  if (!s || s.tool.agent_confidence == null) return []
  return store.tools.filter(
    (e) =>
      e.tool.attribution.kind === "agent" &&
      agentNameMatches(s.tool.name, e.tool.attribution.agent ?? ""),
  )
})

/** Attributed Agent name → the key of that Agent's tool in the
 *  recognition roster (the same-domain jump target). The reported name
 *  word-boundary-matches the roster; Agents absent from the roster get no
 *  link — a link that leads nowhere is a dead link, better not to link */
function attribAgentKey(tool: CliTool): string | null {
  if (tool.attribution.kind !== "agent") return null
  const agent = tool.attribution.agent
  if (!agent) return null
  return (
    store.tools.find((e) => e.tool.agent_confidence != null && agentNameMatches(e.tool.name, agent))
      ?.tool.key ?? null
  )
}

/** Human-readable file size (base 1024; B/KB/MB/GB — the unit strings work in both locales and stay out of the dictionary) */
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

/** Empty states: no tools at all on the machine / a search with no hits /
 *  a view filter with no hits (search quotes the query; an empty search
 *  must not render as matching "") */
const emptyState = computed(() => {
  if (store.tools.length === 0) return { title: t("cli.emptyTitle"), hint: t("cli.emptyHint") }
  if (props.search.trim() !== "")
    return { title: t("cli.noMatch", { query: props.search }), hint: "" }
  if (props.filter === "updatable") return { title: t("cli.updatableEmpty"), hint: "" }
  return { title: t("cli.viewEmpty"), hint: "" }
})

// ---------- Attribution copy (tiered) ----------
function attribCard(tool: CliTool): string {
  if (tool.attribution.kind === "agent")
    return t("cli.attribAgent", { agent: tool.attribution.agent ?? "Agent" })
  if (tool.attribution.kind === "manual_ai") return t("cli.installerAi")
  if (tool.attribution.kind === "manual") return t("cli.attribMine")
  return "" // inferred/unknown stays off cards
}

/** Three-value classification for the list's "Installer" column: manually
 *  installed / AI / uncertain — the column is a classification slot, not a
 *  narrative slot; inferred and unknown both fall to "uncertain", and every
 *  row has a value. Full attribution (who reported / when / evidence)
 *  stays in the detail page */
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

// ---------- Actions ----------
/** Check all (the TitleBar ⟳ context; the spinner belongs to TitleBar's store.checking) */
async function checkAll() {
  try {
    await store.checkUpdates()
  } catch {
    toasts.push(t("cli.checkFailed"), "error")
  }
}

const checkingKey = ref<string | null>(null)
let checkingKeyTimer: ReturnType<typeof setTimeout> | undefined
/** Whether the current single-tool check comes from binding verification
 *  (verifyRepoBinding): failures on the verification path degrade to
 *  silence — verification is exploratory, "nothing found" is a legitimate
 *  outcome, not an exception, and the repo-field secondary copy is the
 *  only feedback; the failure toast of the manual check (checkOne) stays
 *  as is */
let checkingFromVerify = false

/** 15s fallback stop (don't let the button spin forever when the network is
 *  slower than the fallback window; a single registry request times out at
 *  5s). The timeout toast goes only to the manual check: with a manual
 *  click and no reaction, the toast is the only visible channel; on the
 *  verification path the timeout would fight with the secondary copy
 *  (repoNoResult) as a double signal, so it is swallowed */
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

/** Single-tool check (card/detail entry): checks only that tool, leaving
 *  the others alone. Has an update source → registry check (async: the
 *  result flows back via cli-event, the watch below puts out the spinner,
 *  15s fallback); no update source but a custom check command is
 *  configured → runs to completion synchronously and toasts the result,
 *  so it must be put out immediately — the engine broadcasts an event only
 *  when a version number can be parsed from the output (engine.rs
 *  run_cli_user_command); unparseable output or a failed command never
 *  flows back, and waiting on the watch would leave the button spinning
 *  for 15 seconds for nothing */
async function checkOne(entry: CliEntry) {
  if (checkingKey.value) return
  // Dead path with no channel drops out first (the nearby spinner in the status badge slot is driven by busyLabel below)
  if (!entry.checkable && !entry.check_cmd) return
  checkingKey.value = entry.tool.key
  checkingFromVerify = false
  try {
    if (entry.checkable) {
      await store.checkUpdates(entry.tool.key)
    } else {
      const result = await store.runUserCommand(entry.tool.key, "check")
      toasts.push(result ? t("cli.checkResult", { result }) : t("cli.checkNoOutput"))
      checkingKey.value = null
    }
  } catch {
    // The failure already toasted; don't let the spinner hang until the fallback timeout
    checkingKey.value = null
    toasts.push(t("cli.checkFailed"), "error")
    return
  }
  armCheckingFallback()
}

/** In-progress nearby hint: the status badge slot (next to the name)
 *  becomes a spinner and naturally returns to "update available" / "up to
 *  date" when done — the badge slot itself carries both progress and
 *  result, no toast needed. When update and check run at the same time,
 *  show the update (long action first); removal is only initiated from the
 *  detail state, and the badge-slot feedback is the transition before the
 *  card disappears mid-removal */
function busyLabel(key: string): MessageKey | null {
  if (store.runningActions[key] === "update") return "cli.updating"
  if (store.runningActions[key] === "remove") return "cli.removing"
  // Batch update in flight (queued included): v1 doesn't distinguish queued from running; row buttons spin uniformly
  if (isBatchBusy(key)) return "cli.updating"
  if (checkingKey.value === key) return "cli.checking"
  return null
}

// Clear the spinner as soon as the check lands: after the result flows
// back via cli-event, store.tools is recomputed. "Actually landed" can't
// be judged from entry reference changes alone — any unrelated event
// triggers a full refetch and every entry reference changes (unrelated
// actions would put the spinner out early and report wrong results); a
// check action necessarily refreshes checked_at or latest, so use that as
// the landing criterion
watch(
  () => (checkingKey.value ? store.tools.find((e) => e.tool.key === checkingKey.value) : null),
  (entry, prev) => {
    if (!checkingKey.value || !prev || !entry) return
    const landed =
      entry.tool.checked_at_ms !== prev.tool.checked_at_ms || entry.tool.latest !== prev.tool.latest
    if (!landed) return
    clearTimeout(checkingKeyTimer)
    checkingKey.value = null
    // No extra toast for the result: the status badge slot goes from spinner back to "update available"/"up to date"; the nearby view is the result
  },
)

async function rescan() {
  await store.rescan()
}

// ---------- Copy (TitleBar ⋯ menu entry; silent on success — same language as the projects-domain title-bar copy) ----------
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

/** Write entry point for the context menu: acts on the right-clicked
 *  entry (list state has no selectedKey — setUser's detail-state guard
 *  would swallow the action, so menu actions must carry their own target
 *  key) */
async function setUserFor(key: string, patch: CliUserPatch) {
  try {
    await store.setUser(key, patch)
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

// ---------- Detail actions (page-header action row, v6 action placement; elements on the morph-switch path — instant placement) ----------

/** Action row conditions: Update appears only with a new version (or a
 *  self-configured upgrade command), Check only when checkable (registry
 *  source or custom check command); Finder lives in the ⋯ menu (canReveal
 *  is reported to TitleBar), not in the action row. Missing entries
 *  (cli_missing) have no binary to act on — update/check never appear */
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

// ---------- Agent marking (the detail-state ⋯ menu and the inventory
// context menu share the cli-user kind write entry) ----------
// The TitleBar ⋯ menu conditionally shows one item based on the current
// entry's agent state — not an Agent → mark as Agent; auto-detected Agent
// → mark as regular tool; manual mark → restore auto detection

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

/** ⋯ menu "Registry page": the menu entry for the registry link — the ↗
 *  next to the package/repo values in the info table remains the nearby
 *  entry; the two coexist without excluding each other */
function openSelectedRegistry() {
  const s = selected.value
  const url = s ? registryUrl(s.tool, s.repo_url) : null
  if (url) void openExternal(url)
}

/** Update: executes directly — the button is the per-item confirmation;
 *  progress flows back via events, success gets no toast (the rescan is
 *  the result) */
function updateEntry(entry: CliEntry) {
  // Nearby feedback: while running, the action-row button spins
  // (detailUpdating/detailChecking) and returns to a terminal state on
  // completion/failure (the engine has already backfilled versions and
  // rescanned before returning); the failure toast is the only error
  // channel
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

/** Open in terminal (directory semantics): projects → the working
 *  directory; tools → the binary's directory */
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

/** Tool context menu (same shape for card/list rows): same grammar as the
 *  projects-domain context menu — status actions on top, view/open in the
 *  middle, destructive actions at the bottom. All actions reuse existing
 *  channels (check/update/pin/ignore and the two-step uninstall
 *  confirmation entry), adding no new IPC surface; items of pending stubs
 *  without a path are disabled, not hidden (disabled is more honest than
 *  gone — you can see "the capability exists but is unavailable right
 *  now") */
async function onToolContext(entry: CliEntry) {
  const key = entry.tool.key
  // Right-clicking an unselected row: the selection resets to that row
  // (Finder convention). In multi-select, the menu still acts on the
  // right-clicked entry — batch actions don't exist yet, and the menu
  // content doesn't change with multi-selection
  if (!isSelected(key)) selectSingle(key)
  // Missing entries: no binary, so check/update/uninstall are all
  // meaningless — the whole group is omitted (items still in the menu:
  // view/open/copy/pin/ignore/mark)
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
    // Manual fallback for Agent recognition (cli-user.json kind; the final
    // word over scan-based recognition): unmarked offers both directions;
    // marked offers only "restore auto detection"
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
      confirmUninstallFromMenu(entry)
      break
  }
}

/** Context-menu entry: fires the native confirmation directly for any entry (independent of selected) */
function confirmUninstallFromMenu(entry: CliEntry) {
  if (!actionSupported(entry.tool)) return
  void ask(
    t("cli.uninstallBody", { name: entry.tool.name, pkg: entry.tool.package ?? entry.tool.name }),
    {
      title: t("cli.uninstallTitle", { name: entry.tool.name }),
      kind: "error",
      okLabel: t("cli.uninstall"),
      cancelLabel: t("common.cancel"),
    },
  ).then((ok) => {
    if (ok)
      store
        .runAction(entry.tool.key, "uninstall")
        .catch((e: unknown) => toasts.push(tError(e), "error"))
  })
}

/** Two-step uninstall confirmation (⋯ menu = the first step, intent):
 *  native NSAlert with the **error icon** — irreversible, destructive
 *  semantics; cancel (false) does nothing */
function confirmUninstallSelected() {
  const s = selected.value
  if (!s || !actionSupported(s.tool)) return
  void ask(t("cli.uninstallBody", { name: s.tool.name, pkg: s.tool.package ?? s.tool.name }), {
    title: t("cli.uninstallTitle", { name: s.tool.name }),
    kind: "error",
    okLabel: t("cli.uninstall"),
    cancelLabel: t("common.cancel"),
  }).then((ok) => {
    if (ok)
      store
        .runAction(s.tool.key, "uninstall")
        .catch((e: unknown) => toasts.push(tError(e), "error"))
  })
}

/** Two-step confirmation for removing a standalone tool (§3.1: destructive
 *  actions have a single entry): ⋯ menu (the first step, intent, in the
 *  TitleBar) → native NSAlert with the **warning icon** — removed but
 *  recoverable from the Trash (distinct from uninstall's error).
 *  Execution goes through cli_run_action(remove); progress flows back via
 *  events, and the entry disappears as soon as the engine finishes (the
 *  row disappearing is the result, success gets no toast); failure keeps
 *  the action output card + toast around */
function confirmRemoveSelected() {
  const s = selected.value
  if (!s || !removableStandalone(s.tool)) return
  void ask(t("cli.removeBody"), {
    title: t("cli.removeTitle", { name: s.tool.name }),
    kind: "warning",
    okLabel: t("cli.removeConfirm"),
    cancelLabel: t("common.cancel"),
  }).then((ok) => {
    if (ok)
      store.runAction(s.tool.key, "remove").catch((e: unknown) => toasts.push(tError(e), "error"))
  })
}

// ---------- Update all: standby → risk confirmation → serial run →
// persistent result ----------
// The bar pins to the top of the inventory and appears in exactly two
// sidebar views: "Updatable" (updatable) and "Agents" (agents) — the all /
// src:<tag> views never show it; the batch set = the updatable entries
// inside the current view list (derived from scopedList, same order as the
// list). The ≥2 threshold counts within the view (a single item just gets
// its inline ↓ — no need to disturb); the search state collapses it as
// usual (search is a transient context); switching views only hides it
// without losing state — the running/result state is still there when you
// come back. Feedback language (UI-RULES §4): success gets zero toasts,
// the result row takes over; failures aggregate into the result row with
// no toast. The result row is never a dead end: a partial result offers
// "Retry failed" (just the failed subset, no second confirmation) and
// both result phases offer dismiss; the failed rows' inline ↓ still
// retries one at a time, and a failure fixed that way drops off the row
// by itself. After confirmation, the existing single-tool update action
// is called serially, one by one (the front end never runs them
// concurrently; the engine's same-origin queue is a second line of
// defense); while running, the active run's inline row buttons go busy
// in sync.

const updateAllPhase = ref<"idle" | "running" | "done">("idle")
/** In-batch queue: a snapshot of every key this batch has touched (confirmation set plus retried subsets; list refreshes during the run don't rewrite it) — the yield watch's "already processed" set */
const updateAllQueue = ref<UpdateAllItem[]>([])
/** The items being executed right now (the whole batch, or just the failed subset on retry): drives the busy state and the i/n progress */
const updateAllActive = ref<UpdateAllItem[]>([])
/** Current index within the active run (0-based; +1 in the running copy) */
const updateAllIndex = ref(0)
const updateAllResults = ref<UpdateAllOutcome[]>([])

/** Views where the bar appears: only the updatable / agents sidebar views */
const updateBarScoped = computed(() => props.filter === "updatable" || props.filter === "agents")

/** Batch set = the updatable entries inside the current view list (empty
 *  outside those views — the all / src views show no bar and get no batch
 *  semantics; the view list is passed here rather than the full list;
 *  eligibility is still decided in updateAllBatch) */
const updateAllBatchList = computed(() =>
  updateBarScoped.value ? updateAllBatch(scopedList.value) : [],
)

/** Inline busy state for entries of the active run (queued included): v1
 *  doesn't distinguish queued from running — row buttons spin uniformly,
 *  matching the engine's active_actions semantics */
function isBatchBusy(key: string): boolean {
  return updateAllPhase.value === "running" && updateAllActive.value.some((i) => i.key === key)
}

/** Bar visibility: inside an eligible view, not in a search context, and
 *  (standby with ≥2 updatable in view / running / persistent result state;
 *  the result row's yielding reset is in the watch below). Switching away
 *  = the whole bar hides, state preserved */
const updateBarVisible = computed(() => {
  if (!updateBarScoped.value || props.search.trim() !== "") return false
  if (updateAllPhase.value === "idle") return updateAllBatchList.value.length >= 2
  return true
})

/** Presentation model (semantics computed here in the pane; UpdateAllBar only handles looks and copy assembly) */
const updateBarModel = computed<UpdateAllBarModel | null>(() => {
  const phase = updateAllPhase.value
  if (phase === "running") {
    return {
      phase: "running",
      current: updateAllActive.value[updateAllIndex.value]?.name ?? "",
      index: updateAllIndex.value + 1,
      total: updateAllActive.value.length,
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
          // from→to comes from the store's versions before/after the
          // action; when to is unchanged (self-upgrade commands and other
          // forms with no version bump) just report the name, don't force
          // an arrow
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
      failedCount: failed.length,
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
  updateAllActive.value = []
  updateAllIndex.value = 0
  updateAllResults.value = []
}

/** The result row yields on list content, never on view switches (the
 *  batch set follows the view — empty outside, the watch is blocked by
 *  the length<2 guard; switching views only hides without losing state,
 *  and it is still there when you come back). Two triggers:
 *  - a failed entry is no longer updatable anywhere in the list (its
 *    inline ↓ succeeded, its latest got corrected, it was uninstalled):
 *    that failure line is stale and is dropped — judged against the whole
 *    list, not the view, so a view switch never drops it; with no failure
 *    left the row has nothing true to say and clears;
 *  - the next refresh brings an updatable set (≥2) the batch never
 *    processed: reset to standby. Leftovers inside the batch (the failed
 *    / self-upgrade successes with no version change) don't trigger it —
 *    that is exactly what the result row just said; popping the standby
 *    bar again in place would be saying the same sentence twice */
watch(updateAllBatchList, (batch) => {
  if (updateAllPhase.value !== "done") return
  const updatable = new Set(updateAllBatch(store.tools).map((e) => e.tool.key))
  const results = updateAllResults.value
  const kept = results.filter((r) => r.ok || updatable.has(r.key))
  if (kept.length !== results.length) {
    if (!kept.some((r) => !r.ok)) {
      resetUpdateAllBar()
      return
    }
    updateAllResults.value = kept
  }
  if (batch.length < 2) return
  const processed = new Set(updateAllQueue.value.map((i) => i.key))
  if (batch.some((e) => !processed.has(e.tool.key))) resetUpdateAllBar()
})

function requestUpdateAll() {
  if (updateAllBatchList.value.length < 2) return
  // Native NSAlert confirmation (a popup drawn in the webview never looks
  // native, so it uses the ask() channel — same as project deletion; the
  // body is trimmed to a single paragraph, kind only picks the icon, and
  // the button is always system blue). Cancel (false) does nothing
  void ask(t("cli.updateAllConfirmBody"), {
    title: t("cli.updateAllConfirmTitle", { n: updateAllBatchList.value.length }),
    kind: "info",
    okLabel: t("cli.updateAllButton"),
    cancelLabel: t("common.cancel"),
  }).then((ok) => {
    if (ok) confirmUpdateAll()
  })
}

/** Serial advance after confirmation: runOne uses the same action channel
 *  as the inline update (self-configured upgrade commands go through
 *  run_user_command, the rest through package-manager actions); the engine
 *  backfills versions before the action returns (rescan follows), and the
 *  local mirror refresh reads the to of from→to. Failures get no toast —
 *  they aggregate into the result row */
function confirmUpdateAll() {
  const items = updateAllBatchList.value.map(toUpdateAllItem)
  if (items.length === 0) return
  updateAllQueue.value = items
  updateAllResults.value = []
  void runUpdateAll(items)
}

/** Re-run just the failed subset of a partial result (the risk was
 *  confirmed once for the batch; a retry is not a new batch). Entries
 *  gone from the list are skipped; successes already on the row are
 *  kept, so the row keeps reporting the whole batch */
function retryUpdateAllFailed() {
  if (updateAllPhase.value !== "done") return
  const failedKeys = new Set(updateAllResults.value.filter((r) => !r.ok).map((r) => r.key))
  const items = store.tools.filter((e) => failedKeys.has(e.tool.key)).map(toUpdateAllItem)
  if (items.length === 0) {
    resetUpdateAllBar()
    return
  }
  const queued = new Set(updateAllQueue.value.map((i) => i.key))
  updateAllQueue.value = [...updateAllQueue.value, ...items.filter((i) => !queued.has(i.key))]
  const kept = updateAllResults.value.filter((r) => r.ok)
  updateAllResults.value = kept
  void runUpdateAll(items, kept)
}

async function runUpdateAll(items: UpdateAllItem[], keep: UpdateAllOutcome[] = []) {
  updateAllActive.value = items
  updateAllIndex.value = 0
  updateAllPhase.value = "running"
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
    // The engine's coded errors ({code, detail, hint}) carry the real
    // reason (a command not found, a binary outside the toolchain…); the
    // Error-only reader would collapse them into "update failed"
    (e) => errorReason(e) ?? tError(e),
  )
  updateAllResults.value = [...keep, ...outcomes]
  updateAllActive.value = []
  updateAllPhase.value = "done"
  // Reconcile the list once more after completion (each action already
  // triggered its own engine rescan; this only picks up the final
  // snapshot; the watch above handles the yielding reset when the next
  // round of new updatables appears)
  await store.refresh().catch(() => {})
}

// ---------- Right-rail "Common commands" rows ----------
// Registry tools are generated from the source matrix (display mirror —
// the source of truth for execution is engine action.rs); standalone
// tools show the custom commands configured in the manual layer;
// repo-backed tools get a "reinstall to upgrade" copy row (curl|sh is
// never executed by the GUI — piping remote scripts into a shell is a
// security red line; copy it and let the user run it in a terminal)
function actionCommands(
  tool: CliTool,
  pkg: string,
): { install?: string; upgrade: string; uninstall?: string } | null {
  switch (tool.source) {
    case "homebrew":
      // cask and formula are both Homebrew, but the commands must split
      // (a missing --cask would query/uninstall by the formula name);
      // mirrors the cask branch in engine action.rs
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
      // The displayed form omits the --version tail argument the engine
      // appends when executing (an implementation detail for a fast
      // non-interactive exit) — typing this in a terminal refreshes the
      // cache just the same
      return { upgrade: `npx -y ${pkg}@latest` }
    default:
      return null
  }
}

/** Clicking a common-command row: select the whole command line and write
 *  it to the clipboard (the selection itself is the feedback — no copy
 *  icon, no toast, per the silent-copy-on-success discipline; clipboard
 *  write failures are extremely rare and the selection is already a
 *  visible action, so no feedback surface is added for it) */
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
    /* Silent on failure (the selection is already a visible action; no separate feedback surface) */
  }
}

const railCommands = computed(() => {
  const sel = selected.value
  if (!sel) return []
  const rows: { label: string; cmd: string }[] = []
  const pkg = sel.tool.package
  // Gated by update source (npx gets an upgrade row but no uninstall
  // row); missing rows are not rendered — npx has no "install" semantics
  // (cache state, no persistent install), and uninstalling is npm cache
  // clean's territory
  if (pkg && updateSupported(sel.tool)) {
    const c = actionCommands(sel.tool, pkg)
    if (c) {
      if (c.install) rows.push({ label: t("cli.cmdInstall"), cmd: c.install })
      rows.push({ label: t("cli.cmdUpgrade"), cmd: c.upgrade })
      if (c.uninstall) rows.push({ label: t("cli.cmdUninstall"), cmd: c.uninstall })
    }
  }
  // Repo-backed tools: the verbatim install command (curl … | sh) is the upgrade channel — copy only, never execute
  if (sel.repo_url && sel.tool.install_cmd) {
    rows.push({ label: t("cli.cmdReinstall"), cmd: sel.tool.install_cmd })
  }
  if (sel.check_cmd) rows.push({ label: t("cli.cmdCheck"), cmd: sel.check_cmd })
  if (sel.update_cmd) rows.push({ label: t("cli.cmdSelfUpdate"), cmd: sel.update_cmd })
  return rows
})

// ---------- Custom command configuration (tools without an update source; click-to-edit like the note) ----------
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
  // Focus immediately after render: unmounting the button drops focus
  // back to body; without focusing, the first few characters get
  // swallowed (seen on a real machine: tapd-cli got saved as apd-cli)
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
  // Update-source verification loop: as soon as a binding lands, verify
  // once automatically — the user's intent is explicit, so reuse the
  // single-tool check channel (the GUI path passes force=true, bypassing
  // the TTL). The result drives the existing state machine (found =
  // version matches / update available; not found = stay "not checked",
  // with the repo-field secondary copy explaining honestly). Clearing the
  // binding (empty string) doesn't trigger it
  if (field === "repo" && value) void verifyRepoBinding(sel.tool.key)
}

/** Post-binding single-tool verification: same spinner/fallback machinery
 *  as checkOne (badge slot shows checking, 15s timeout puts it out), but
 *  it skips the entry.checkable gate — the entry inside the save callback
 *  is still the old snapshot (the event hasn't flowed back), so
 *  checkability follows the engine's latest verdict.
 *  Failures degrade to silence: verification is exploratory, "nothing
 *  found / check failed" is a legitimate outcome, not an exception — the
 *  repo-field secondary copy (repoNoResult / the not-checked state) is
 *  the only feedback; an error toast appearing alongside it would be two
 *  signals fighting; the manual check's failure toast is unchanged
 *  (checkOne).
 *  Concurrent queuing: if a check happens to be running when the binding
 *  lands, you can't just return and swallow it (a saved-but-unverified
 *  binding is a silent hole) — record the pending-verification key and
 *  fire it once the current check ends (the watch below sees checkingKey
 *  go null); the single-tool check with force is idempotent, so resending
 *  has no side effects */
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
    // Verification failure stays silent: the secondary copy is the only feedback; but the spinner can't be left hanging
    checkingKey.value = null
    return
  }
  armCheckingFallback()
}

// Queued re-dispatch: when the current check ends (checkingKey goes null
// — the result-landed watch / the failure catch / the 15s fallback all
// converge here), dispatch the queued binding verification. After the
// component unmounts, the watch is destroyed with the setup scope and
// won't re-fire outside the domain
watch(checkingKey, (now, prev) => {
  if (prev && !now && pendingVerifyKey) {
    const key = pendingVerifyKey
    pendingVerifyKey = null
    void verifyRepoBinding(key)
  }
})

/** Repo URL shape (front-end mirror of the engine's parse_repo_url
 *  validation, catching obvious typos; the final authority is the engine
 *  — an unparseable value simply doesn't take effect, no bad data gets
 *  stored) */
function looksLikeRepoUrl(value: string): boolean {
  return /^(https?:\/\/|git@)?[\w.-]+\.[a-z]{2,}(:|\/)[\w./-]+$/i.test(value)
}

// ---------- Detail context reporting (TitleBar detail state + basis for the App sidebar full-screen overlay) ----------

/** Agent mark state: a manual kind is present → manual; otherwise by
 *  presence of auto detection → auto / none (the TitleBar ⋯ menu
 *  conditionally shows one of "mark as Agent / mark as regular tool /
 *  restore auto detection" based on it, sharing the write entry with the
 *  inventory context menu) */
function agentStateOf(s: CliEntry): "none" | "auto" | "manual" {
  if (s.kind !== undefined) return "manual"
  return s.tool.agent_confidence != null ? "auto" : "none"
}

const detailCtx = computed(() => {
  const s = selected.value
  if (!s) return null
  // Missing entries (cli_missing): no binary → uninstall/remove are no
  // longer legitimate actions; terminal/Finder are naturally unavailable
  // with the path absent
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
    // Agent mark state (same derivation as the context menu's three kind
    // items, one single write point): a manual kind is present → manual;
    // otherwise by presence of auto detection → auto / none
    agentState: agentStateOf(s),
  }
})
watch(detailCtx, (v) => emit("detail-change", v))
// Report the list selection count (App status bar); zeroes out on unmount (domain switch-away)
watch(listSelectedIds, (v) => emit("selection-change", v.length))
// On unmount (domain switched away), leftover context would leave the TitleBar stuck in detail state; clear the fallback timer too
onUnmounted(() => {
  emit("detail-change", null)
  emit("selection-change", 0)
  clearTimeout(checkingKeyTimer)
})

// ---------- Note (click the value area to edit directly; blur/Enter auto-saves, Esc discards) ----------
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
  // Clearing = empty string (over IPC, null deserializes as "no change" — a serde trap)
  await setUser({ note: noteDraft.value.trim() })
}

function cancelNoteEdit() {
  // Clear editing before blurring: an input being unmounted doesn't dispatch blur; saveNote's guard is the second safety net
  noteEditing.value = false
}

// ---------- Attribution-fix sheet (form and focus management live in CliAttrFixSheet; only the toggle and save semantics stay here) ----------
const attrFixOpen = ref(false)

function openAttrFix() {
  attrFixOpen.value = true
}

/** The ↗ link on the detail attribution row: jumps to the attributed Agent's tool detail (same domain; target from attribAgentKey) */
function openAttribAgent() {
  const key = selected.value ? attribAgentKey(selected.value.tool) : null
  if (key) void openToolDetail(key)
}

async function onAttrFixSave(choice: "mine" | "ai" | "unknown", agent: string) {
  attrFixOpen.value = false
  // "Uncertain" = clear the manual attribution: goes through the explicit clear_attribution (null would become "no change")
  if (choice === "unknown") {
    await setUser({ clear_attribution: true })
  } else if (choice === "mine") {
    await setUser({ attribution: "mine" })
  } else {
    await setUser({ attribution: { ai: { agent: agent.trim() || undefined } } })
  }
}

// ---------- Action output card (live tail of update/uninstall/custom commands; cold-open backfills from the engine archive) ----------
const actionLog = computed(() =>
  selectedKey.value ? store.actionLogs[selectedKey.value] : undefined,
)
/** Asymmetric card visibility: it appears only while running or when the
 *  last run failed — the success card collapses on end, and the result is
 *  presented nearby by the badge slot (this top slot is reserved for
 *  things "happening now / needing attention") */
const visibleActionLog = computed(() => {
  const log = actionLog.value
  return log && (log.running || log.ok === false) ? log : undefined
})
/** Action kind → same copy key as the badge/menu */
const ACTION_KIND_LABEL: Record<string, MessageKey> = {
  check: "cli.checkUpdates",
  update: "cli.update",
  uninstall: "cli.uninstall",
  remove: "cli.removeAction",
}
const actionLogBox = ref<HTMLElement | null>(null)
// Auto-stick the live tail to the bottom (don't disturb manual scroll-up through history — stick only while running)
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

// ---------- Help manual (right-rail collapsible card, v6, migrated from
// the TitleBar 📖; runs help through three channels on demand for the
// full text) ----------
// Subcommands are not shown by default; clicking the card runs help in
// real time and presents the CLI's raw output in full — no parsing, no
// caching, the verbatim text is the truth (click again to collapse;
// reopening refetches)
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
    // Show the failure state inside the panel (the manual is an explicit action; silence would read as no response); the next click retries
    helpManual.value = { key: s.tool.key, loading: false, text: "", failed: true }
  }
}

watch(selectedKey, (key) => {
  if (!key) return
  // Cold-open backfill for the action output card (fetch the engine archive when there's no local tail; an existing tail means events are already streaming)
  void store.backfillActionLog(key)
})

// ---------- Detail open/close (View Transitions: anchors land in the DOM before the morph starts; see the vt.ts contract) ----------
const transitioningKey = ref<string | null>(null)

async function openDetail(key: string) {
  if (selectedKey.value) return
  noteEditing.value = false
  // Entering the detail leaves the list context: clear the multi-select;
  // the cursor stays on the row just opened — back in the inventory, Tab
  // re-enters the region with the landing pointing at the row the user
  // last saw (same as the gallery)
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

/** Landing for reverse-index rows / attribution links: in detail state,
 *  go straight to the target — the shared anchor .vt-cli-card cross-fades
 *  old and new details (the list is already unmounted in detail state, so
 *  there is no second anchor); in list state it is the same path as a
 *  regular open */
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

/** Cross-domain direct open (the project detail's "local tools" row →
 *  tool detail, orchestrated by App): lands directly in detail state.
 *  The starting point is the projects domain (the tool cards are not on
 *  screen), so there is no morph anchor to pair — no withViewTransition,
 *  instant placement (VT rule: cross-domain switches introduce no new
 *  morph names) */
function openToolDetailDirect(key: string) {
  noteEditing.value = false
  transitioningKey.value = null
  selectedKey.value = key
}

/** Sidebar "Agents" group entry → open that Agent's detail (roster
 *  entries behave the same as list-row clicks: find the recognized Agent
 *  tool entry by name, land via the openToolDetail morph). If not found
 *  (snapshot not ready yet, etc.) stay silent and do nothing */
async function openAgentDetail(name: string) {
  const entry = store.tools.find((e) => e.tool.agent_confidence != null && e.tool.name === name)
  if (entry) await openToolDetail(entry.tool.key)
}

/** Esc closes the detail (window-level): a WKWebView click doesn't
 *  guarantee focus lands (the four pitfalls in AGENTS.md); when focus
 *  falls back to body, the pane root div's keydown never fires — the
 *  projects domain likewise goes through App's document-level
 *  onGlobalKeydown; this domain keeps its own copy of that fallback.
 *  Layered gate: when a sheet/confirmation is open, Esc belongs to it
 *  (each arbitrates via its own isTopmost; this listener registers first
 *  and fires first, so it must yield); Esc while editing the note is
 *  intercepted by the input's .stop. */
function onWindowKeydown(e: KeyboardEvent) {
  if (e.key !== "Escape") return
  if (attrFixOpen.value || noteEditing.value) return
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
  <!-- Region keyboard model (aligned with the project gallery): the pane
       root holds tabindex + data-tools-region; arrows/⌘A/Enter act only
       while focus is in this region; gallery-unfocused/is-pressing reuse
       the gallery's unfocused-gray/anti-flash classes (the CSS applies to
       is-selected/row-selected on [data-row-id] rows, the same visual
       language as the projects domain). Esc goes through the window-level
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
    <!-- Tool detail: mutually exclusive with the inventory (aligned with
         the App gallery ↔ ServiceDetail pattern) — content-layer tokens
         are vibrancy translucent colors, and an overlapping floating layer
         would let the inventory bleed through as overlapping text, so the
         inventory must unmount and the detail owns the document flow. The
         morph anchor .vt-cli-card shares a group with the card; the card
         island's bg-card-bg matches ServiceDetail (the detail fills the
         content area) -->
    <div
      v-if="selected"
      class="vt-cli-card flex h-full min-h-0 w-full select-text flex-col bg-card-bg"
      role="dialog"
      :aria-label="selected.tool.name"
    >
      <!-- Detail page header (v6 dheadrow): identity on the left (20px name
           + status pill + version right beside it — version and status are
           two halves of one fact; putting them at opposite ends makes
           readers bounce back and forth; + description line), action group
           at top right (icon + text dual encoding, flush with the right
           edge of the rail below to form the "right = actions and output"
           zone). The action row sits on the card ↔ detail morph switch
           path — instant placement, keep only the hover transition-colors
           -->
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
              <!-- Missing state: a warn badge replaces the status pill — the
                   most important fact at this moment is "the CLI is gone", so
                   the four version states step aside; the action row omits
                   update/check (see the computeds below) -->
              <span
                v-if="selected.tool.cli_missing"
                class="inline-flex shrink-0 items-center gap-[6px] text-[12.5px] font-semibold text-status-warning-deep"
              >
                <span class="h-[7px] w-[7px] rounded-full bg-status-warning" />
                {{ t("cli.missingBadge") }}
              </span>
              <!-- Pills are allowed in the detail page header (DESIGN-SPEC:
                   the single spot for a page's most important status);
                   spec-aligned with StatusBadge. Tools without an update
                   source have no status to state — none is shown (no
                   "not checked" lies) -->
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
              <!-- Version follows the pill directly: the concrete number
                   answers "is there an update"; only the new-version arrow
                   uses accent (missing entries carry no update arrow —
                   there is no "newer" to go to) -->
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
            <!-- Description line (registry description, written after the server fetch; not rendered when absent) -->
            <p
              v-if="selected.tool.description"
              class="mt-1.5 truncate text-[12.5px] text-ink-secondary"
              :title="selected.tool.description"
            >
              {{ selected.tool.description }}
            </p>
            <!-- Missing explanation: the same one-liner as the inventory
                 subline — nothing installed, so nothing to update or
                 uninstall; configuration facts like login/MCP keep being
                 probed in the detail -->
            <p
              v-if="selected.tool.cli_missing"
              class="mt-1 text-[12px] leading-relaxed text-status-warning-deep"
            >
              {{ t("cli.missingNote") }}
            </p>
          </div>
          <!-- Action row (object-level high frequency): Update (only with a
               new version, first position, **accent solid primary button**
               per the archived detail-fix prototype; geometry stays
               identical to the other buttons — no self-promoted sizing) →
               Check for updates (omitted for tools without an update source).
               Revealing in Finder is a low-frequency triage action in the
               tools domain → lives in the TitleBar ⋯ menu;
               low-frequency/destructive actions likewise live in the ⋯
               menu. Buttons spin in place while running -->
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

      <!-- fgrid info block + right rail (scroll area like ServiceDetail;
           the page carries information and object-level actions; the
           TitleBar keeps only record-level management) -->
      <div data-parity="detail-scroll" class="min-h-0 flex-1 overflow-x-hidden overflow-y-auto px-6 pb-8 lg:px-8">
        <div class="flex items-start gap-6">
        <section class="min-w-0 max-w-[700px] flex-1">
          <!-- Base info fgrid: a two-column grid with labels riding above
               values — each cell is its own unit, cells are separated only
               by whitespace with no row dividers (avoiding the "same row =
               same group" misread), and the whole block is bounded by
               hairlines top and bottom; short facts pair up in two columns
               (package|source / installed|License / attribution|note /
               recognized via|repo / check command|upgrade command / file
               size|code signing), long values (bundled commands / the
               executable path) finish as .wide spanning both columns;
               name/version are not repeated — the page header already
               says them -->
          <div data-parity="detail-fgrid" class="fgrid">
            <div class="fcell">
              <small>{{ t("cli.infoPackage") }}</small>
              <div v-if="selected.tool.package" class="fval mono flex min-w-0 items-baseline gap-2">
                <span class="min-w-0 break-all text-ink">{{ selected.tool.package }}</span>
                <!-- The registry link travels with the value (the former right-rail package card was folded in) -->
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
            <!-- License (fetched from the registry; rendered only when present) -->
            <div v-if="selected.tool.license" class="fcell">
              <small>{{ t("cli.infoLicense") }}</small>
              <div class="fval">{{ selected.tool.license }}</div>
            </div>
            <div class="fcell">
              <small>{{ t("cli.infoAttrib") }}</small>
              <div class="fval flex min-w-0 items-baseline gap-2">
                <!-- Attribution is click-to-fix (same interaction language
                     as the note): clicking the value area opens the fix
                     sheet — attribution's editor is a pick-one-of-three
                     form, carried by a sheet rather than inline input; the
                     hover background hint matches the note row. The value
                     area is followed by a ↗ link (same form as the
                     registry link): when attributed to an Agent in the
                     recognition roster, it jumps to that Agent's detail
                     (same domain; coexists with the fix entry without
                     excluding it) -->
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
                <!-- Note is click-to-edit: clicking the value area enters input directly (auto-focused); blur/Enter saves, Esc discards -->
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
            <!-- Recognized via (the evidence source of Agent recognition;
                 rendered only for the roster/manual states — None and
                 legacy sniffed values (stale cache from before a degraded
                 first scan) don't render; leave the unknown its dignity)
                 -->
            <div
              v-if="selected.tool.agent_confidence && selected.tool.agent_confidence in AGENT_CONF_LABEL"
              class="fcell"
            >
              <small>{{ t("cli.infoAgentConfidence") }}</small>
              <div class="fval">{{ t(AGENT_CONF_LABEL[selected.tool.agent_confidence]) }}</div>
            </div>
            <!-- Login state (Agent metadata probing, engine agent_meta.rs):
                 rendered only for recognized Agents with a probed value
                 (true/false) — a missing config file (credentials may live
                 in the Keychain, etc.) = undefined, not rendered (leave
                 the unknown its dignity; dot + text language like the
                 code-signing row) -->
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
            <!-- Version-source repo (install source and version source are
                 decoupled): a tool without a registry source gains GitHost
                 version tracking once a repo URL is set; auto-layer
                 inferred values can be overwritten directly -->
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
                  <!-- The releases link travels with the value (the former right-rail repo card was folded in) -->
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
              <!-- Honest secondary copy of the binding verification loop: a
                   repo binding stuck at "not checked" = the binding found
                   no result (wrong address / repo has no version tags /
                   network failure all look alike — a git-source failure
                   doesn't write latest, and we honestly stay "not checked"
                   rather than pretend verification happened); hidden while
                   the post-binding verification spinner is up -->
              <p
                v-if="selected.repo_url && selected.status === 'not_checked' && !detailChecking"
                class="mt-1 text-[11px] leading-snug text-ink-muted"
              >{{ t("cli.repoNoResult") }}</p>
            </div>
            <!-- Custom command configuration (click-to-edit, empty string
                 clears): the check command appears only for tools without
                 an update source (registry/repo is already the check
                 channel); the upgrade command is open to any source
                 without a package-manager upgrade channel —
                 standalone/unknown/pipx/go/npx, plus tools with a repo URL
                 -->
            <!-- The manual check-command editor is hidden for tools with a
                 default check channel — but a STALE manual command (the
                 source changed under it, or it was configured before the
                 tool was recognized) must stay visible, or it silently
                 shadows the default channel with no way to clear it -->
            <div v-if="!selected.checkable || selected.check_cmd" class="fcell">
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
            <div v-if="!updateSupported(selected.tool) || selected.update_cmd" class="fcell">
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
            <!-- File facts of standalone-installed tools (the engine fills
                 them only for Standalone/Unknown without package
                 semantics): size from fs metadata; signing from a codesign
                 query — signed gets a green dot / unsigned a warning dot,
                 undeterminable (None) doesn't render -->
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
            <!-- Bundled commands: first line = the tool itself, the rest =
                 commands shipped in the same package; no row is taken when
                 there are none. The former right-rail bins card was folded
                 into the table; the command list is a long value, .wide
                 spans both columns -->
            <div v-if="(selected.tool.bins?.length ?? 0) > 0" class="fcell wide">
              <small>{{ t("cli.infoBins") }}</small>
              <div class="fval mono leading-relaxed">
                <span>{{ selected.tool.name }}</span>
                <span v-for="binName in selected.tool.bins" :key="binName" class="block text-ink-secondary">{{ binName }}</span>
              </div>
            </div>
            <!-- Executable (long path): spans both columns to finish — the
                 rhythm of two short columns → one long tail. Plain text,
                 selectable by dragging (copying is done via mouse
                 selection) -->
            <div class="fcell wide">
              <small>{{ t("cli.infoPath") }}</small>
              <div class="fval mono text-ink">{{ selected.tool.path || "—" }}</div>
            </div>
          </div>

          <!-- Used by projects (Tools×Projects dependency index): rendered
               only when used_by has values — None / empty array = no
               registered project has it in its dependencies (recomputed by
               the engine every scan round); no empty state, no guidance
               copy. Row = folder icon + project name; clicking jumps
               cross-domain to that project's detail via App orchestration
               (instant placement); the payload carries a stable id (App
               resolves by id; name is display-only, older data without an
               id falls back to name) -->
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

          <!-- MCP mounts (Agent metadata probing, standalone block; after
               the fgrid, before the reverse index): rendered only for
               recognized Agents with mcp_servers present — undefined (not
               adapted / no config file) doesn't render; Some([]) renders
               the block + an honest empty state. Row = server name (mono);
               a list containing noterm = that Agent is wired into NoTerm
               (the bootstrap channel: our own MCP server is mounted there,
               an authoritative data point) → an accent text badge on the
               right edge (no pills in dense areas) -->
          <div
            v-if="selected.tool.agent_confidence != null && selected.tool.mcp_servers != null"
            class="mt-5"
          >
            <h3 class="mb-2 text-[12px] font-semibold text-ink-muted">{{ t("cli.mcpMounts") }}</h3>
            <!-- Unfilled list: rows separated only by hairlines, the same
                 treatment as the left column's field area — stacked
                 gray boxes would make Commands lose its emphasis; the icon
                 is a 16px small symbol slot, no full-row color blocks -->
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

          <!-- Version history timeline (v6 .tl form): rendered only when
               version_history has values — brew/git sources have no
               per-version release times, so the engine always returns None
               (honest degradation; install time is never passed off as
               release time). Row = version (mono 600) + relative time
               (muted) + mark (current install = neutral / first slot and
               ≠ current = latest in accent text); a colored dot + vertical
               connector on the left (no connector on the last row). Entries
               are capped at 8 on the server side. Unfilled, laid directly
               on the page (matching the rail's container strategy for
               list-type content — the timeline carries its own dots and
               connectors, and a gray box would only cut it out of the
               page); max-h as a scroll fallback (rarely triggered within 8
               rows × 28px; hidden scrollbars are a global convention) -->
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
                <!-- Dot + connector column (.tldot): the dot is colored by
                     its mark, the connector is hairline and broken on the
                     last row. w-px rather than 0.5px: hairline is already
                     16% opacity so 1px carries the same visual weight, and
                     at DPR 1 (e2e) a 0.5px element width collapses to 0
                     -->
                <div class="flex flex-col items-center" aria-hidden="true">
                  <span class="mt-[5px] h-2 w-2 shrink-0 rounded-full" :class="histDot(histMark(point, i))" />
                  <span
                    v-if="i < (selected.tool.version_history?.length ?? 0) - 1"
                    class="my-[3px] w-px flex-1 bg-hairline"
                  />
                </div>
                <!-- The last row's tighter spacing (pb-1) uses a
                     conditional class instead of a last: variant — the
                     body div is the last child within its row, so last:
                     would hit every row (hit once: all row spacing
                     collapsed to 4px and the connectors got squeezed out)
                     -->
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

          <!-- Installed by this Agent (exclusive to details of tools
               recognized as Agents): the reverse index of attribution data
               (AttributionKind=agent with a matching reported name); rows
               are clickable and jump to that tool's detail (same domain,
               detail→detail morphs straight into place). The empty state
               is an honest statement, no guidance copy -->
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

 <!-- Right rail = the actions & output zone (matching the DetailLiveRail card
             language, uniformly 410px (main:rail = 4:3)): action output /
             common commands (copyable) / help manual (the collapsible card
             migrated from the TitleBar in v6, runs --help on demand). When
             all three are absent the whole rail is not rendered and the
             left table goes full width naturally -->
        <aside
          v-if="
            railCommands.length > 0 ||
            visibleActionLog ||
            selected.tool.path
          "
          class="flex w-[410px] min-w-0 shrink-0 flex-col gap-3"
        >
          <!-- Action output (update/uninstall/custom commands): pinned to
               the top — during execution it is the rail's most important
               content; the title carries a spinner while running and keeps
               the terminal state afterwards for review -->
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
              <!-- A failed card can be closed manually (dismiss it once you're done investigating; the next action brings it back automatically) -->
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
            <!-- Label above, value below (aligned with .panel/.cmd: the
                 label is 11px muted, the command line is white with rounded
                 corners — the row itself is the click target: clicking
                 selects and copies the whole line; the selection is the
                 feedback, no copy icon anymore -->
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
          <!-- Help manual collapsible card (v6: migrated from the TitleBar
               📖 into the rail): clicking runs --help → -h → help through
               three channels in real time for the full text (no caching;
               reopening refetches), click again to collapse; pending stubs
               without a path get no entry -->
          <!-- Long, low-frequency reference info: no card container — a
               top divider + small heading, body laid directly on the page
               background, eliminating "gray on gray"; the page's single
               emphasized container is reserved for common commands -->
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

    <!-- Scanning (first inventory not ready ≠ empty result; don't flash a misleading "no tools found") -->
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

    <!-- Empty result (still empty after scanning / empty domain / no
         filter or search hits). Batch running/result states are the
         exception: the result row is the only feedback channel for
         success/failure (success gets zero toasts) — after the batch
         clears the updatable set the view is empty, but the bar stays
         pinned at the top so the empty state doesn't crowd out the result
         row -->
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

    <!-- Card grid (spec-aligned with ProjectCard: 150px equal height,
         hairline, hover only adds shadow and darkens the border). Region
         keyboard model: cards themselves are not focusable (like the
         gallery); arrows select via the pane root cursor, Enter opens the
         detail; ⌘/⇧ click multi-selects, plain click opens the detail.
         The Update-all bar is pinned above the scroll area — the
         running/result state never scrolls away with the inventory -->
    <div v-else-if="props.viewForm === 'card'" class="flex min-h-0 min-w-0 flex-1 flex-col">
      <UpdateAllBar
        v-if="updateBarVisible && updateBarModel"
        :model="updateBarModel"
        data-parity="update-bar"
        class="mx-3 mt-3"
        @run="requestUpdateAll"
        @retry="retryUpdateAllFailed"
        @dismiss="resetUpdateAllBar"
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
                <!-- Rows in the card grid are independent; the pin icon
                     appears only when pinned (the list row's fixed slot
                     exists for cross-row alignment; cards have no shared
                     baseline, and an empty slot would only look confusing)
                     -->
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
              <!-- Missing state: a warn badge replaces the four version
                   states (the archived cli-tools v2 prototype: warning dot +
                   warning-deep text, the dot + text language for dense
                   areas) -->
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
            <!-- Source + version: label 12px secondary, value mono 11.5
                 semibold (same spec as the project card's field rows);
                 missing entries carry no update arrow in the version
                 column (no "newer" to go to) -->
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
              <!-- Subline prefers the note (what the user wrote matters
                   most); without a note it shows the install time, and
                   multi-command packages append the command count (an
                   aggregate marker). Missing = the plain-language
                   explanation replaces the whole line (warn color; the
                   narrow card column allows wrapping — no truncating
                   "restored automatically after reinstall") -->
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

          <!-- Action row: shared .control-btn (v5 §6 neutral button) +
               attribution (inferred/unknown stays off cards). When
               attributed to an Agent in the recognition roster, the whole
               segment is clickable → jumps to that Agent's detail (same
               domain); .stop keeps it from triggering the card's own
               detail-open, and statically it looks identical to plain
               text. With a new version (or a self-configured upgrade
               command) the update button comes first — it is the tool's
               highest-frequency action on the card; check comes second.
               Neither button is colored by state (v5 rule). Missing
               entries: no binary to act on — the update/check group is not
               rendered -->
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

    <!-- List form: memo-style rows (rounded hover fill, no row dividers, aligned with the project list) -->
    <div v-else class="flex min-h-0 min-w-0 flex-1 flex-col">
      <!-- The Update-all bar is pinned above the column header, never scrolling with the inventory -->
      <UpdateAllBar
        v-if="updateBarVisible && updateBarModel"
        :model="updateBarModel"
        data-parity="update-bar"
        class="mx-3 mt-3"
        @run="requestUpdateAll"
        @retry="retryUpdateAllFailed"
        @dismiss="resetUpdateAllBar"
      />
      <div class="mx-3 flex shrink-0 items-center gap-4 border-b-[0.5px] border-hairline py-[9px] pl-3 pr-4 text-[11px] font-semibold tracking-[0.2px] text-ink-muted">
        <span class="flex w-[14px] shrink-0 justify-center" aria-hidden="true" />
        <span class="min-w-0 flex-[1.5] truncate">{{ t("cli.colName") }}</span>
        <span class="w-[88px] shrink-0">{{ t("cli.colSource") }}</span>
        <span class="w-[165px] shrink-0">{{ t("cli.colVersion") }}</span>
        <span class="w-[110px] shrink-0">{{ t("cli.colInstaller") }}</span>
      </div>
      <!-- pt-[10px]: the mask's top 10px fade must land on padding —
           otherwise, at rest, the first row gets partially eaten by the
           fade; while scrolling, rows passing through the fade band look
           the same either way. listbox + aria-activedescendant follows the
           keyboard cursor (aligned with the project list) -->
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
              <!-- Missing state: a warn text badge replaces the four version states -->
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
            <!-- Subline: note and package coexist (the note is the human
                 language, the package is identity; neither should be
                 squeezed out); a package equal to the command name carries
                 no information and is omitted. When both are empty the
                 whole row is not rendered — a placeholder empty slot would
                 push the name off the vertical centerline of the other
                 columns. Missing = the plain-language explanation takes
                 over (warn color; list columns are narrow, the full text
                 goes into the title attribute) -->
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

    <!-- Attribution-fix sheet: focus trap/initial focus/Esc/focus return
         are built into CliAttrFixSheet (the useModalFocus + isTopmost
         overlay a11y recipe) -->
    <CliAttrFixSheet
      v-if="attrFixOpen && selected"
      :tool="selected.tool"
      @close="attrFixOpen = false"
      @save="onAttrFixSave"
    />



  </div>
</template>
