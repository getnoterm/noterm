<script setup lang="ts">
import {
  Check,
  ChevronDown,
  ChevronsUpDown,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  Loader2,
  Pencil,
  Play,
  RotateCw,
  Search,
  Square,
} from "@lucide/vue"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue"
import DetailAccessCard from "@/components/DetailAccessCard.vue"
import DetailActivityCard from "@/components/DetailActivityCard.vue"
import DetailResourcesCard from "@/components/DetailResourcesCard.vue"
import SegGroup from "@/components/SegGroup.vue"
import StatusBadge from "@/components/StatusBadge.vue"
import { cliSourceMeta } from "@/lib/cliSources"
import { api } from "@/lib/commands"
import { failReasonText, t, tError } from "@/lib/i18n"
import { openExternal } from "@/lib/opener"
import { stackBg, stackColor } from "@/lib/stacks"
import type { LiveDetail, ServiceSnapshot } from "@/lib/types"
import { useNow } from "@/lib/useNow"
import { formatDateTime, formatUptime, isEditableTarget, portOfUrl, tildePath } from "@/lib/utils"
import { useCliToolsStore } from "@/stores/clitools"
import { useLogsStore } from "@/stores/logs"
import { useToastsStore } from "@/stores/toasts"

const props = defineProps<{
  snapshot: ServiceSnapshot
  /** Current tab (controlled: state owned by App, the TitleBar tab strip follows it) */
  tab: "info" | "logs"
}>()

const logs = useLogsStore()
const toasts = useToastsStore()

// ---------- Local tools (the project-side view of the Tools×Projects dependency index) ----------
const clitools = useCliToolsStore()
const localTools = computed(() => clitools.localToolsOf(props.snapshot.config.id))

const emit = defineEmits<{
  "update:tab": [tab: "info" | "logs"]
  /** Header action row: start/stop/restart are handed to App for uniform execution and failure attribution */
  start: []
  stop: []
  restart: []
  /** Opens the edit dialog (the header action row "Edit config"; context menus route through App) */
  edit: []
  /** Right-click on the detail surface: App aggregates the header actions + ⋯ menu into a native context menu */
  menu: []
  /** Cross-domain jump (Tools×Projects dependency index): row click → App orchestrates the domain switch and direct navigation */
  "open-tool": [toolKey: string]
}>()
const activeTab = computed({
  get: () => props.tab,
  set: (v) => emit("update:tab", v),
})

// ---------- Live data single-point polling ----------
// History belongs to the engine ring; mounting backfills the full curve (no
// warm-up flatline), and the 3s poll uses one command; tab switches don't
// tear it down (info/logs share one copy), switching projects resets it
const live = ref<LiveDetail | null>(null)
let liveTimer: ReturnType<typeof setInterval> | null = null

async function refreshLive() {
  try {
    live.value = await api.liveDetail(props.snapshot.config.id)
  } catch {
    /* transient states like the project just being deleted: the next poll self-heals, the panel keeps old values without flicker */
  }
}

onMounted(() => {
  void refreshLive()
  liveTimer = setInterval(() => void refreshLive(), 3000)
})

onBeforeUnmount(() => {
  if (liveTimer) clearInterval(liveTimer)
})

watch(
  () => props.snapshot.config.id,
  () => {
    live.value = null
    void refreshLive()
  },
)

// ---------- Detail-page logs (the global stream reused, filtered by project) ----------
const recentLogs = computed(() =>
  logs.entries.filter((l) => l.project === props.snapshot.config.id).slice(-200),
)

const logQuery = ref("")
const logFilter = ref<"all" | "out" | "err">("all")

watch(
  () => props.snapshot.config.id,
  () => {
    logQuery.value = ""
    logFilter.value = "all"
    stickBottom = true
    followPaused.value = false
  },
)

const matchedLogs = computed(() => {
  const q = logQuery.value.trim().toLowerCase()
  return recentLogs.value.filter((l) => {
    if (logFilter.value === "out" && l.stream !== "out") return false
    if (logFilter.value === "err" && !(l.stream === "err" || l.level === "error")) return false
    return !q || l.msg.toLowerCase().includes(q)
  })
})

const logBody = ref<HTMLElement | null>(null)
const followPaused = ref(false)
let stickBottom = true

function onLogScroll() {
  const el = logBody.value
  if (!el) return
  stickBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 16
  followPaused.value = !stickBottom
}

function backToBottom() {
  const el = logBody.value
  if (el) el.scrollTop = el.scrollHeight
  stickBottom = true
  followPaused.value = false
}

watch(
  () => matchedLogs.value.length,
  async () => {
    if (!stickBottom) return
    await new Promise((r) => requestAnimationFrame(r))
    const el = logBody.value
    if (el) el.scrollTop = el.scrollHeight
  },
)

const logSearchInput = ref<HTMLInputElement | null>(null)

defineExpose({
  focusLogSearch: () => {
    emit("update:tab", "logs")
    nextTick(() => {
      if (logSearchInput.value) logSearchInput.value.focus()
      else requestAnimationFrame(() => logSearchInput.value?.focus())
    })
  },
})

/** Port: same source as cards (parsed from the access URL) */
const port = computed(() => portOfUrl(props.snapshot.config.url))

const now = useNow()

const uptime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  if (!startedAt || props.snapshot.state.status !== "running") return null
  return formatUptime(startedAt, now.value)
})

const startTime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  return startedAt ? formatDateTime(startedAt) : null
})

// ---------- Status pill (composed: process alive × port reachable) ----------
// running composes both signals: latest probe failed = running but no
// response (amber); any other running = running (green). stopped/error/
// starting keep the plain StatusBadge (finer semantics)
const status = computed(() => props.snapshot.state.status)
const running = computed(() => status.value === "running")

const unreachable = computed(() => {
  if (!running.value) return false
  const probes = live.value?.probes ?? []
  const last = probes[probes.length - 1]
  return last != null && !last.ok
})

/** Primary action button (the single primary button follows state):
 *  reachable → open; no response → restart; stopped/error → start; No UI
 *  running has no primary button (the "open" semantics don't exist for that
 *  tier). Tabs (Info/Logs) live in the TitleBar; the header keeps only
 *  object-level actions */
const primaryAction = computed<"open" | "restart" | "start" | null>(() => {
  if (running.value) {
    if (unreachable.value) return "restart"
    return openable.value ? "open" : null
  }
  return "start"
})

/** Has "open" semantics: an access URL is configured and it's not No UI (the third open_with tier lacks it entirely) */
const openable = computed(() => !!props.snapshot.config.url && !props.snapshot.config.no_ui)

/** "Open" on the URL row: opens the access URL in the system browser; failure feedback goes to the project log */
async function openUrl() {
  const url = props.snapshot.config.url
  if (!url) return
  try {
    await openExternal(url)
  } catch (e) {
    logs.push(props.snapshot.config.id, "error", t("detail.logOpenUrlFailed", { error: String(e) }))
  }
}

/** Right-click anywhere on the detail surface pops the aggregated action
 *  menu (built in App). Editable fields keep the system copy/paste menu
 *  (shared guard with the global contextmenu interceptor). */
function onContextMenu(e: MouseEvent) {
  if (isEditableTarget(e.target)) return
  e.preventDefault()
  emit("menu")
}

// ---------- Error block (inside the Runtime card) ----------
const errorHuman = computed(() => failReasonText(props.snapshot.state, { withDetail: false }))
const errorTech = computed(() => {
  const s = props.snapshot.state
  if (s.exit_code != null && s.exit_code !== 0) return `exit ${s.exit_code}`
  return s.message && s.fail_reason ? s.message : null
})

// ---------- Configuration card inline editing (only the note is
// click-to-edit; command/path are redefining fields and go through the
// dialog. Hover hints with a recess, focus lifts to white, Enter/blur saves,
// Esc reverts. Persistence goes through update_project and flows back via
// the projects-changed event) ----------
const config = computed(() => props.snapshot.config)
const editingField = ref<false | "note">(false)
const editDraft = ref("")
const savingField = ref(false)
const editInputRef = ref<HTMLInputElement | null>(null)

function startEdit() {
  if (savingField.value) return
  editDraft.value = config.value.note ?? ""
  editingField.value = "note"
  // Focus explicitly: in WKWebView an input swapped in by a click isn't
  // guaranteed to receive focus, and the blur semantics (commit on blur)
  // depend on it holding focus first
  void nextTick(() => editInputRef.value?.focus())
}

function cancelEdit() {
  editingField.value = false
}

async function saveEdit() {
  if (!editingField.value) return
  const original = config.value.note ?? ""
  const value = editDraft.value.trim()
  editingField.value = false
  if (value === original) return
  await patchConfig({ note: value || undefined })
}

/** Blur fallback: a WKWebView click on an unfocused area may not move DOM
 *  focus off the input (same root as the AGENTS.md focus-chain pitfall), so
 *  blur never fires and the editing state wedges — the capture-phase
 *  pointerdown commits whenever the click is outside the input (idempotent:
 *  when blur does arrive later, the field is already cleared) */
function onDocPointerdownCommit(e: Event) {
  if (editingField.value == null) return
  const target = e.target
  if (target instanceof Node && editInputRef.value?.contains(target)) return
  void saveEdit()
}

onMounted(() => document.addEventListener("pointerdown", onDocPointerdownCommit, true))
onBeforeUnmount(() => document.removeEventListener("pointerdown", onDocPointerdownCommit, true))

/** Config patch: full config + partial fields (update_project replaces wholesale); errors go to a toast */
async function patchConfig(
  patch: Partial<Pick<typeof config.value, "command" | "note" | "restart">>,
) {
  try {
    await api.updateProject({ ...config.value, ...patch, id: config.value.id })
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

const restartModel = computed({
  get: () => config.value.restart ?? "never",
  set: (v) => void patchConfig({ restart: v as "never" | "on_failure" | "always" }),
})

// ---------- Env vars (masked display + eye toggle; complex edits go through the edit dialog) ----------
const envMasked = ref(true)
const envEntries = computed(() => Object.entries(config.value.env))

/** Copy the recent output block (with timestamps) for pasting to an Agent / colleague while debugging */
const logCopied = ref(false)
let logCopiedTimer: ReturnType<typeof setTimeout> | undefined

async function copyLogBundle() {
  const text = recentLogs.value.map((l) => `${l.time} ${l.msg}`).join("\n")
  try {
    await writeText(text)
  } catch (e) {
    logs.push(props.snapshot.config.id, "error", t("common.copyFailed", { error: String(e) }))
    return
  }
  logCopied.value = true
  clearTimeout(logCopiedTimer)
  logCopiedTimer = setTimeout(() => (logCopied.value = false), 1500)
}

/** Middle-truncated path (same ~ abbreviation as list/cards): the leading
 *  segment is ellipsized away and the trailing project name stays fully
 *  readable — reading weight is on "which project is this", not the
 *  intermediate directory levels */
const pathParts = computed(() => {
  const full = tildePath(props.snapshot.config.path)
  const last = full.lastIndexOf("/")
  if (last <= 0) return { head: "", tail: full }
  return { head: full.slice(0, last + 1), tail: full.slice(last + 1) }
})

/** Paths that fit the value-column budget render as ONE text node: the
 *  two-span flex split (for middle truncation) puts the halves in
 *  separate flex items, and WebKit serializes a selection crossing them
 *  with a line break — copied paths must come out as one line. Over
 *  budget the split layout returns; 46 matches shortPath's budget. */
const pathText = computed(() => tildePath(props.snapshot.config.path))
const PATH_FITS_BUDGET = 46
</script>

<template>
  <div
    class="vt-project-card flex h-full min-h-0 w-full flex-col bg-card-bg"
    @contextmenu="onContextMenu"
  >
    <!-- Detail header: identity in the left column (name + composed status
         pill + access URL primary link row), action group at the top right
         (tabs + state-driven primary button + neutral secondary buttons).
         The action row sits on the morph switch path — it lands instantly;
         the primary button follows state -->
    <div class="shrink-0 px-6 pt-4 pb-3 lg:px-8">
      <div class="flex items-start justify-between gap-6">
        <div class="min-w-0">
          <div class="flex min-w-0 items-center gap-3">
            <div
              data-parity="detail-title"
              class="cursor-text truncate text-[20px] leading-tight font-bold tracking-tight text-ink select-text"
              :title="snapshot.config.name"
            >
              {{ snapshot.config.name }}
            </div>
            <!-- running composes the "process × reachable" two-signal pill; other statuses use the finer-grained badge -->
            <span
              v-if="running"
              class="inline-flex shrink-0 items-center gap-1.5 rounded-full px-2.5 py-[3px] text-[12px] font-medium"
              :class="
                unreachable
                  ? 'bg-status-warning/10 text-status-warning-deep'
                  : 'bg-status-running/12 text-status-running-deep'
              "
            >
              <span
                class="h-[6px] w-[6px] rounded-full bg-current"
                aria-hidden="true"
              />
              {{ unreachable ? t("detail.pillUnreachable") : t("detail.pillHealthy") }}
            </span>
            <StatusBadge v-else :status="status" />
            <span
              v-if="status === 'error' && snapshot.state.started_at_ms"
              class="shrink-0 text-[12px] text-ink-muted"
            >
              {{ t("detail.lastAttempt", { time: formatDateTime(snapshot.state.started_at_ms) }) }}
            </span>
          </div>
          <!-- The access URL is promoted to the primary link: directly under
               the title, clickable; copying goes through mouse selection
               (one-click copy on value rows is retired). No UI services
               don't render it at all -->
          <div
            v-if="openable"
            class="mt-1 flex items-center gap-1.5 font-mono text-[12px]"
          >
            <button
              type="button"
              class="min-w-0 max-w-[420px] truncate border-b-[0.5px] border-transparent text-ink transition-colors hover:border-ink-muted disabled:pointer-events-none disabled:opacity-40"
              :title="t('detail.tipOpenUrl')"
              :disabled="status !== 'running'"
              @click="openUrl"
            >
              {{ snapshot.config.url }}
            </button>
          </div>
        </div>
        <div
          data-parity="detail-actions"
          class="flex shrink-0 flex-wrap items-center justify-end gap-2 pt-px"
        >
          <!-- Primary button follows state: reachable → open; no response →
               restart; stopped/error → start; No UI running has no primary
               button -->
          <button
            v-if="primaryAction === 'open'"
            type="button"
            class="btn-primary"
            @click="openUrl"
          >
            <ExternalLink class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("ctx.openUrl") }}
          </button>
          <button
            v-else-if="primaryAction === 'restart'"
            type="button"
            class="btn-primary"
            @click="emit('restart')"
          >
            <RotateCw class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("common.restart") }}
          </button>
          <button
            v-else-if="primaryAction === 'start'"
            type="button"
            class="btn-primary"
            :disabled="status === 'starting'"
            @click="emit('start')"
          >
            <Loader2 v-if="status === 'starting'" class="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            <Play v-else class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("common.start") }}
          </button>
          <!-- Neutral secondary buttons (stop first, keeping primary/secondary contrast clear) -->
          <template v-if="running">
            <button type="button" class="btn-secondary" :disabled="status === 'starting'" @click="emit('stop')">
              <Square class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("common.stop") }}
            </button>
            <button
              v-if="primaryAction !== 'restart'"
              type="button"
              class="btn-secondary"
              @click="emit('restart')"
            >
              <RotateCw class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("common.restart") }}
            </button>
            <button
              v-if="openable && primaryAction !== 'open'"
              type="button"
              class="btn-secondary"
              @click="openUrl"
            >
              <ExternalLink class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("ctx.openUrl") }}
            </button>
          </template>
          <button
            v-if="!running && openable"
            type="button"
            class="btn-secondary opacity-35"
            disabled
          >
            <ExternalLink class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("ctx.openUrl") }}
          </button>
          <!-- Edit config: always available, independent of service state
               (UI-RULES §3.1 action-row resident) -->
          <button type="button" class="btn-secondary" @click="emit('edit')">
            <Pencil class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("detail.tipEdit") }}
          </button>
        </div>
      </div>
    </div>

    <!-- Info tab: two columns of cards — left: runtime facts +
         configuration + activity; right: access check + resources. Wraps and
         stacks automatically in narrow content areas -->
    <div
      v-if="activeTab === 'info'"
      data-parity="detail-scroll"
      class="min-h-0 flex-1 select-text overflow-x-hidden overflow-y-auto px-6 pb-8 lg:px-8"
    >
      <div class="flex flex-wrap items-start gap-5">
        <!-- Left column: runtime facts → configuration → activity → local tools -->
        <div class="flex min-w-[320px] flex-1 flex-col gap-4">
          <section class="dcard">
            <h3 class="mb-1 text-[12.5px] font-semibold text-ink">{{ t("detail.runtime") }}</h3>
            <!-- Error block: localized attribution + technical detail, one line each (text-selectable; one-click copy retired) -->
            <div
              v-if="errorHuman"
              class="border-t-[0.5px] border-hairline py-2.5 first:border-t-0"
            >
              <span class="block w-fit text-[12.5px] font-medium text-status-error-deep">
                {{ errorHuman }}
              </span>
              <span
                v-if="errorTech"
                class="block w-fit font-mono text-[11.5px] text-status-error-deep"
              >
                {{ errorTech }}
              </span>
            </div>
            <div class="drow" :class="errorHuman ? '' : 'border-t-0'">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.port") }}</span>
              <div class="min-w-0 font-mono text-[12px] text-ink">
                <span v-if="port">{{ port }}</span>
                <span v-else class="text-ink-muted">—</span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.pid") }}</span>
              <div class="min-w-0 font-mono text-[12px] text-ink">
                <span v-if="snapshot.state.pid">{{ snapshot.state.pid }}</span>
                <span v-else class="text-ink-muted">—</span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.startedAt") }}</span>
              <span class="min-w-0 font-mono text-[12px] text-ink">{{ startTime ?? "—" }}</span>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.uptime") }}</span>
              <span class="min-w-0 font-mono text-[12px] text-ink">{{ uptime ?? "—" }}</span>
            </div>
          </section>

          <section class="dcard">
            <h3 class="mb-1 text-[12.5px] font-semibold text-ink">{{ t("detail.configuration") }}</h3>
            <!-- Value-row interaction language: one-click copy is retired
                 (copy = global mouse selection); inline editing keeps only
                 low-risk fields — the note (click to edit) and auto-restart
                 (dropdown). Command/path are project-redefining fields where
                 a wrong edit breaks launching outright; they go through the
                 dialog (header action row "Edit config"); the remaining
                 value rows are selectable plain text -->
            <div class="drow border-t-0">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.command") }}</span>
              <div class="min-w-0 select-text font-mono text-[12px] text-ink">
                {{ snapshot.config.command }}
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.path") }}</span>
              <!-- Single text node while the path fits; the span must be
                   fit-content (inline-block), NOT a full-width block —
                   triple-click paragraph selection extends to the box
                   edge, and a block box would swallow the trailing blank
                   of the column (selection must end at the text, like
                   the common-commands rows). Full text lives in the DOM
                   under CSS truncation; middle-truncated head/tail spans
                   only when over budget; title carries the full path in
                   both layouts. Plain text, selectable -->
              <div
                class="min-w-0 select-text font-mono text-[12px] text-ink"
                :title="snapshot.config.path"
              >
                <span
                  v-if="pathText.length <= PATH_FITS_BUDGET"
                  class="inline-block max-w-full truncate whitespace-nowrap"
                >
                  {{ pathText }}
                </span>
                <span v-else class="flex min-w-0 items-baseline">
                  <span class="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">{{ pathParts.head }}</span>
                  <span class="shrink-0 whitespace-nowrap">{{ pathParts.tail }}</span>
                </span>
              </div>
            </div>
            <!-- Auto-restart: enum fields use the native dropdown. Styling =
                 macOS System Settings look (.nt-select): borderless at rest,
                 arrows on a gray pill, whole-control gray on hover; the menu
                 is still system-hosted -->
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("dialog.restartLabel") }}</span>
              <div class="relative w-fit">
                <select
                  v-model="restartModel"
                  class="nt-select -ml-2.5 text-[12px]"
                  :aria-label="t('dialog.restartLabel')"
                >
                  <option value="never">{{ t("dialog.restartNever") }}</option>
                  <option value="on_failure">{{ t("dialog.restartOnFailure") }}</option>
                  <option value="always">{{ t("dialog.restartAlways") }}</option>
                </select>
                <span class="nt-select-pill" aria-hidden="true">
                  <ChevronsUpDown class="h-3 w-3 text-ink-secondary" />
                </span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("dialog.noteLabel") }}</span>
              <div class="min-w-0">
                <input
                  v-if="editingField === 'note'"
                  ref="editInputRef"
                  v-model="editDraft"
                  type="text"
                  class="-mx-1.5 w-[calc(100%+12px)] rounded-[6px] border-[0.5px] border-hairline-strong bg-field-focus px-1.5 py-0.5 text-[12px] text-ink outline-none"
                  spellcheck="false"
                  @keydown.enter.prevent="saveEdit"
                  @keydown.esc="cancelEdit"
                  @blur="saveEdit"
                />
                <span
                  v-else
                  class="-mx-1.5 block w-[calc(100%+12px)] truncate rounded-[6px] border-[0.5px] border-transparent px-1.5 py-0.5 text-[12px] transition-colors hover:bg-fill-hover"
                  :class="snapshot.config.note ? 'text-ink' : 'text-ink-muted'"
                  :title="t('detail.clickToEdit')"
                  @click="startEdit()"
                >
                  {{ snapshot.config.note || t("detail.noNote") }}
                </span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.stacksLabel") }}</span>
              <div class="flex min-w-0 flex-wrap items-center gap-1.5">
                <span
                  v-for="stack in snapshot.config.stacks"
                  :key="`stack-${stack.name}`"
                  class="rounded-[6px] px-1.5 py-0.5 text-[11px] font-medium leading-[16px]"
                  :style="{ color: stackColor(stack.name), backgroundColor: stackBg(stackColor(stack.name)) }"
                >
                  {{ stack.name }}<template v-if="stack.version"> · {{ stack.version }}</template>
                </span>
                <span
                  v-for="tag in snapshot.config.tags"
                  :key="`tag-${tag}`"
                  class="rounded-full bg-fill px-[9px] py-px text-[12px] leading-[18px] text-ink-secondary"
                >
                  {{ tag }}
                </span>
                <span
                  v-if="!snapshot.config.stacks?.length && !snapshot.config.tags?.length"
                  class="text-[12px] text-ink-muted"
                >
                  —
                </span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.tabEnv") }}</span>
              <div class="min-w-0">
                <!-- The empty state has no "add variable" link (value rows
                     carry no actions; env-var editing goes through the card
                     header's "Edit config" into the dialog) -->
                <div v-if="envEntries.length === 0" class="text-[12px] text-ink-muted">
                  {{ t("detail.emptyEnv") }}
                </div>
                <div v-else class="flex items-center gap-2">
                  <span class="font-mono text-[12px] text-ink">
                    {{ t("detail.envCount", { n: envEntries.length }) }}
                  </span>
                  <button
                    type="button"
                    class="shrink-0 text-ink-muted transition-colors hover:text-ink"
                    :title="envMasked ? t('detail.envShow') : t('detail.envHide')"
                    :aria-label="envMasked ? t('detail.envShow') : t('detail.envHide')"
                    @click="envMasked = !envMasked"
                  >
                    <EyeOff v-if="envMasked" class="h-3.5 w-3.5" />
                    <Eye v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
                <div v-if="envEntries.length > 0 && !envMasked" class="mt-1 space-y-0.5">
                  <div
                    v-for="[key, value] in envEntries"
                    :key="key"
                    class="grid grid-cols-[130px_1fr] items-baseline gap-3"
                  >
                    <span class="break-all font-mono text-[11.5px] font-semibold text-ink">{{ key }}</span>
                    <span class="break-all font-mono text-[11.5px] text-ink-secondary">{{ value }}</span>
                  </div>
                </div>
              </div>
            </div>
          </section>

          <!-- Activity (closes the left column; reading weight sits on facts and configuration) -->
          <DetailActivityCard :events="live?.events ?? []" />

          <!-- Local tools (Tools×Projects dependency index): rendered only on hits -->
          <div v-if="localTools.length > 0" class="dcard">
            <h3 class="mb-1 text-[12.5px] font-semibold text-ink">{{ t("detail.localTools") }}</h3>
            <button
              v-for="[toolKey, toolName] in localTools"
              :key="toolKey"
              type="button"
              class="focus-ring flex w-full min-w-0 cursor-pointer items-baseline gap-3 border-t-[0.5px] border-hairline py-2 text-left transition-colors first:border-t-0 first:pt-1 hover:bg-fill-hover"
              :title="t('detail.localToolsJump', { name: toolName })"
              @click="emit('open-tool', toolKey)"
            >
              <span class="min-w-0 flex-1 truncate font-mono text-[12.5px] font-semibold text-ink">{{ toolName }}</span>
              <span class="shrink-0 text-[11px] text-ink-muted">
                {{ t(cliSourceMeta(clitools.tools.find((e) => e.tool.key === toolKey)?.tool.source ?? "unknown").label) }}
              </span>
            </button>
          </div>
        </div>

        <!-- Right rail: access check + resources (data injected by this component's single-point poll) -->
        <div class="flex w-[clamp(280px,32%,360px)] shrink-0 flex-col gap-4">
          <DetailAccessCard :snapshot="snapshot" :live="live" />
          <DetailResourcesCard :snapshot="snapshot" :live="live" />
        </div>
      </div>
    </div>

    <!-- Logs tab: full-height body + search/filter + auto-follow -->
    <div v-else class="relative flex min-h-0 flex-1 flex-col px-6 pb-6 lg:px-8">
      <div class="flex shrink-0 items-center gap-2.5">
        <div
          class="flex h-[28px] w-[200px] items-center gap-1.5 rounded-[6px] border-[0.5px] border-hairline bg-fill px-2.5 transition-colors focus-within:border-hairline-strong focus-within:bg-card-bg"
        >
          <Search class="h-3 w-3 shrink-0 text-ink-muted" />
          <input
            ref="logSearchInput"
            v-model="logQuery"
            type="text"
            :placeholder="t('detail.searchLogs')"
            :aria-label="t('detail.searchLogs')"
            class="w-full border-none bg-transparent text-[12.5px] leading-none text-ink outline-none placeholder:text-ink-muted"
            @keydown.esc="logQuery = ''"
          />
        </div>
        <SegGroup
          v-model="logFilter"
          class="w-[168px]"
          fill
          :options="[
            { value: 'all', label: t('logs.all') },
            { value: 'out', label: t('logs.out') },
            { value: 'err', label: t('logs.err') },
          ]"
        />
        <span class="text-[11px] text-ink-muted" :title="t('detail.truncatedHint')">
          {{ t("detail.recentCount", { n: recentLogs.length }) }}
          <template v-if="logQuery">
            · {{ t("detail.matchCount", { n: matchedLogs.length }) }}
          </template>
        </span>
      </div>
      <div class="relative mt-3 flex min-h-0 flex-1">
        <div
          ref="logBody"
          role="log"
          :aria-label="t('detail.recentLogs')"
          class="log-selectable min-h-0 w-full overflow-y-auto rounded-[8px] bg-fill p-4 font-mono text-[11px] leading-relaxed select-text cursor-text"
          @scroll="onLogScroll"
        >
          <div v-for="(log, i) in matchedLogs" :key="i" class="py-[2px] pl-[63px] [text-indent:-63px]">
            <span class="mr-[10px] text-ink-muted">{{ log.time }}</span>
            <span
              class="break-words"
              :class="log.level === 'error' ? 'text-status-error-deep' : 'text-ink-secondary'"
            >
              {{ log.msg }}
            </span>
          </div>
          <div v-if="matchedLogs.length === 0" class="py-10 text-center text-ink-muted">
            {{ logQuery ? t("detail.noLogMatch", { query: logQuery }) : t("detail.noLogs") }}
          </div>
        </div>
        <button
          type="button"
          class="absolute right-3 top-3 text-ink-muted transition-colors hover:text-ink"
          :title="t('detail.copyLogs')"
          :aria-label="t('detail.copyLogs')"
          @click="copyLogBundle"
        >
          <Check v-if="logCopied" class="h-3.5 w-3.5 text-status-running" />
          <Copy v-else class="h-3.5 w-3.5" />
        </button>
      </div>

      <Transition name="fade-y">
        <button
          v-if="followPaused"
          type="button"
          class="absolute inset-x-0 bottom-10 mx-auto flex h-9 w-9 cursor-pointer items-center justify-center rounded-full border-[0.5px] border-hairline bg-card-bg text-ink-secondary shadow-[var(--nt-shadow-float)] transition-colors hover:text-ink"
          :title="t('logs.toBottom')"
          :aria-label="t('logs.toBottom')"
          @click="backToBottom"
        >
          <ChevronDown class="h-4 w-4" />
        </button>
      </Transition>
    </div>
  </div>
</template>
