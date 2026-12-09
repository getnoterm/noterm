<script setup lang="ts">
import { ExternalLink, Loader2, Play, Square } from "@lucide/vue"
import { computed, ref } from "vue"
import { failReasonText, locale, statusLabel, t } from "@/lib/i18n"
import { openExternal } from "@/lib/opener"
import type { ServiceSnapshot } from "@/lib/types"
import { useNow } from "@/lib/useNow"
import { formatUptime, portOfUrl, shortPath } from "@/lib/utils"
import { useLogsStore } from "@/stores/logs"
import { serviceActions } from "@/stores/projects"

const props = defineProps<{
  snapshot: ServiceSnapshot
  /** View Transitions anchor flag (the clicked row; shares the active-project-card layer with cards) */
  transitioning?: boolean
  /** Multi-select state (Cmd/Shift clicks are maintained by App) */
  selected?: boolean
}>()

const emit = defineEmits<{
  open: []
  openLogs: []
  menu: [pos: { x: number; y: number }]
  selectToggle: []
  selectRange: []
}>()

const logs = useLogsStore()

/** Click semantics: Cmd/Ctrl toggles selection, Shift range-selects, plain click opens detail */
function onClick(e: MouseEvent) {
  if (e.metaKey || e.ctrlKey) {
    emit("selectToggle")
    return
  }
  if (e.shiftKey) {
    emit("selectRange")
    return
  }
  emit("open")
}

/** Status dot color (a miniature of the plain-language status: the color is the status, no text space) */
const dotClass = computed(() => {
  switch (props.snapshot.state.status) {
    case "running":
      return "bg-status-running"
    case "starting":
      return "bg-status-warning animate-pulse"
    case "error":
      return "bg-status-error"
    default:
      return "bg-status-stopped"
  }
})

const isRunning = computed(() => props.snapshot.state.status === "running")

/** Start/stop button direction semantics: while starting it shows "stop" (consistent with cards) */
const running = computed(
  () => props.snapshot.state.status === "running" || props.snapshot.state.status === "starting",
)

/** Port: same source as cards (parsed from the manually entered access URL) */
const port = computed(() => portOfUrl(props.snapshot.config.url))

const now = useNow()

const uptime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  // Count uptime only while running: the error state keeps the last attempt's timestamp, and showing "running for x hours" would contradict "failed to start" on the same screen
  if (!startedAt || props.snapshot.state.status !== "running") return null
  return formatUptime(startedAt, now.value)
})

/** Name column second line: errors show the plain-language attribution first
 *  (red, with the "failed to start:" prefix — raw errors are panic amplifiers
 *  for non-terminal users), clickable to jump straight to the logs tab;
 *  otherwise the note (hidden when identical to the name); an empty value
 *  keeps the slot so the row height stays stable */
const nameSub = computed(() => {
  if (props.snapshot.state.status === "error") {
    const text = failReasonText(props.snapshot.state) ?? ""
    if (text) return { text: t("common.startFailedPrefix", { message: text }), error: true }
  }
  const note = props.snapshot.config.note ?? ""
  if (note && note !== props.snapshot.config.name) return { text: note, error: false }
  return { text: "", error: false }
})

const busy = ref(false)

/** Inline actions: the error-state retry goes through restart to clear the leftover waiter; the rest are start/stop */
async function runAction(kind: "start" | "stop" | "restart", ev?: MouseEvent) {
  if (busy.value)
    return // hand focus back proactively: leftover focus from the click must not pin the hover action group on screen
  ;(ev?.currentTarget as HTMLElement | null)?.blur()
  busy.value = true
  try {
    if (kind === "start") await serviceActions.start(props.snapshot.config.id)
    else if (kind === "stop") await serviceActions.stop(props.snapshot.config.id)
    else await serviceActions.restart(props.snapshot.config.id)
  } catch (e) {
    logs.push(
      props.snapshot.config.id,
      "error",
      t("app.actionFailed", {
        action: t(
          kind === "start" ? "common.start" : kind === "stop" ? "common.stop" : "common.restart",
        ),
        error: String(e),
      }),
    )
  } finally {
    busy.value = false
  }
}

async function openUrl() {
  const url = props.snapshot.config.url
  if (!url) return
  try {
    await openExternal(url)
  } catch (e) {
    logs.push(props.snapshot.config.id, "error", t("detail.logOpenUrlFailed", { error: String(e) }))
  }
}
</script>

<template>
  <!-- Iron rule (the vt.ts orchestration contract): this row sits on the
       card↔detail switch path — App stamps the anchor class (transitioning)
       and the row carries no enter/leave transitions of its own; hover
       backgrounds switch instantly via background rather than
       transition-colors, avoiding a second animation clock during the morph.
       Notes-style rounded inset row: no inter-row separators, hover/selected
       = rounded fill. -->
  <div
    class="list-grid group relative mx-3 my-[2px] cursor-pointer rounded-[8px] py-[10px] pl-3 pr-4 hover:bg-fill-active"
    :class="[
      snapshot.state.status === 'error' ? 'bg-status-error/[0.06]' : '',
      transitioning ? 'vt-project-card' : '',
      selected ? 'row-selected' : '',
    ]"
    :aria-label="`${snapshot.config.name}${locale === 'en' ? ', ' : '，'}${statusLabel(snapshot.state.status)}`"
    @click="onClick"
    @contextmenu.prevent.stop="emit('menu', { x: $event.clientX, y: $event.clientY })"
  >
    <!-- Status dot (centered in the 14px column): running gets a pulsing ring, starting blinks, the rest are static dots -->
    <span class="flex justify-center" aria-hidden="true">
      <span v-if="isRunning" class="relative flex h-[7px] w-[7px]">
        <span class="absolute inset-0 rounded-full bg-status-running" />
        <span class="absolute inset-0 animate-pulse-ring rounded-full bg-status-running" />
      </span>
      <span v-else class="h-[7px] w-[7px] rounded-full" :class="dotClass" />
    </span>

    <!-- Name column: name (+ running/starting badge) / note underneath
         (switches to the "failed to start:" attribution on error, clickable
         to jump straight to the logs tab) -->
    <div class="min-w-0">
      <div class="flex items-center gap-2 overflow-hidden whitespace-nowrap">
        <span class="truncate text-[12.5px] font-semibold text-ink">
          {{ snapshot.config.name }}
        </span>
        <span
          v-if="isRunning"
          class="shrink-0 text-[11px] font-semibold text-status-running-deep"
        >
          {{ t("list.running") }}
        </span>
        <span
          v-else-if="snapshot.state.status === 'starting'"
          class="shrink-0 text-[11px] font-semibold text-status-warning-deep"
        >
          {{ t("status.starting") }}
        </span>
      </div>
      <div
        class="mt-px h-[13px] overflow-hidden whitespace-nowrap text-[11px] leading-[13px]"
        :title="nameSub.text"
      >
        <!-- Error attribution: plain-language prefix + click jumps to logs (the handiest self-rescue path) -->
        <span
          v-if="nameSub.text && nameSub.error"
          class="block cursor-pointer truncate text-status-error-deep"
          :title="nameSub.text"
          @click.stop="emit('openLogs')"
        >
          {{ nameSub.text }}
        </span>
        <span v-else-if="nameSub.text" class="block truncate text-ink-muted">
          {{ nameSub.text }}
        </span>
      </div>
    </div>

    <!-- Path column: vertically centered in its own column, the ~ abbreviation saves horizontal space, hover shows the full path -->
    <div
      class="truncate font-mono text-[11.5px] text-ink-muted"
      :title="snapshot.config.path"
    >
      {{ shortPath(snapshot.config.path) }}
    </div>

    <!-- Port column: right-aligned fixed width (context makes the colon unnecessary); empty when no port -->
    <div class="text-right font-mono text-[11.5px] text-ink-secondary">
      {{ port ?? "" }}
    </div>

    <!-- Uptime column: bold green while running (deep variant, AA contrast),
         "—" otherwise. Plain persistent text — start/stop/open live in a
         separate action column, so reading info and reaching actions no
         longer compete -->
    <div
      class="text-right font-mono text-[11.5px] whitespace-nowrap"
      :class="isRunning ? 'font-semibold text-status-running-deep' : 'text-ink-muted'"
    >
      {{ uptime ?? "—" }}
    </div>

    <!-- Action column: "open" is persistent while running (a vibe coder's
         first action shouldn't hide in hover), "retry" is persistent on
         error; start/stop appear on hover (pointer-events follows, no
         invisible click hot zones). tabindex=-1: the keyboard reaches
         start/stop via Space (region model), Tab never enters the row -->
    <div class="flex items-center justify-end gap-1">
      <button
        v-if="snapshot.state.status === 'error'"
        type="button"
        class="icon-btn"
        :disabled="busy"
        :title="t('card.retry')"
        tabindex="-1"
        @click.stop="runAction('restart')"
      >
        <Loader2 v-if="busy" class="h-3.5 w-3.5 animate-spin" />
        <Play v-else class="h-3.5 w-3.5" />
      </button>
      <template v-else-if="running">
        <button
          v-if="snapshot.config.url && !snapshot.config.no_ui"
          type="button"
          class="icon-btn disabled:opacity-40"
          :disabled="snapshot.state.status !== 'running'"
          :title="t('detail.tipOpenUrl')"
          tabindex="-1"
          @click.stop="openUrl"
        >
          <ExternalLink class="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          class="icon-btn pointer-events-none opacity-0 group-hover:pointer-events-auto group-hover:opacity-100"
          :disabled="busy"
          :title="t('common.stop')"
          tabindex="-1"
          @click.stop="runAction('stop', $event)"
        >
          <Loader2 v-if="busy" class="h-3.5 w-3.5 animate-spin" />
          <Square v-else class="h-3.5 w-3.5" />
        </button>
      </template>
      <button
        v-else
        type="button"
        class="icon-btn pointer-events-none opacity-0 group-hover:pointer-events-auto group-hover:opacity-100"
        :disabled="busy"
        :title="t('common.start')"
        tabindex="-1"
        @click.stop="runAction('start', $event)"
      >
        <Loader2 v-if="busy" class="h-3.5 w-3.5 animate-spin" />
        <Play v-else class="h-3.5 w-3.5" />
      </button>
    </div>
  </div>
</template>
