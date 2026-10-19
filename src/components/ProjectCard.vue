<script setup lang="ts">
import { ExternalLink, Loader2, Play, Square } from "@lucide/vue"
import { computed, ref } from "vue"
import StatusBadge from "@/components/StatusBadge.vue"
import { failReasonText, t, tError } from "@/lib/i18n"
import { openExternal } from "@/lib/opener"
import type { ServiceSnapshot } from "@/lib/types"
import { STARTING_WINDOW_MS } from "@/lib/types"
import { useNow } from "@/lib/useNow"
import { formatUptime, portOfUrl, tildePath } from "@/lib/utils"
import { useLogsStore } from "@/stores/logs"
import { serviceActions } from "@/stores/projects"

const props = defineProps<{
  snapshot: ServiceSnapshot
  /** View Transitions anchor flag (the clicked card) */
  transitioning?: boolean
  /** Multi-select state (Cmd/Shift clicks are maintained by App) */
  selected?: boolean
}>()

const emit = defineEmits<{
  open: []
  menu: [pos: { x: number; y: number }]
  selectToggle: []
  selectRange: []
}>()

const logs = useLogsStore()

/** Error-line copy: localized by fail_reason code (technical detail appended), falls back to the raw message without a code */
const failText = computed(() => failReasonText(props.snapshot.state))

async function handleOpenUrl() {
  const url = props.snapshot.config.url
  if (!url) return
  try {
    await openExternal(url)
  } catch (e) {
    logs.push(props.snapshot.config.id, "error", t("detail.logOpenUrlFailed", { error: String(e) }))
  }
}

/** Port: parsed from the manually entered access URL */
const port = computed(() => portOfUrl(props.snapshot.config.url))

const now = useNow()

/** Boot display window: the first seconds after entering running still show "starting" (the process is up, the service may not be ready) */
const booting = computed(() => {
  if (props.snapshot.state.status !== "running") return false
  const startedAt = props.snapshot.state.started_at_ms
  return startedAt != null && now.value - startedAt < STARTING_WINDOW_MS
})

/** Uptime: shown only while running/starting */
const uptime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  // Count uptime only while running: the error state keeps the last attempt's timestamp, and showing "running for x hours" would contradict "failed to start" on the same screen
  if (!startedAt || props.snapshot.state.status !== "running") return null
  return formatUptime(startedAt, now.value)
})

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

/** Card-level actions: skip the detail page; the error-state retry uses restart to clear the leftover waiter */
const busy = ref(false)

function actionLabel(kind: "start" | "stop" | "restart"): string {
  if (kind === "start") return t("common.start")
  if (kind === "stop") return t("common.stop")
  return t("card.retry")
}

async function runAction(kind: "start" | "stop" | "restart") {
  if (busy.value) return
  busy.value = true
  try {
    if (kind === "start") await serviceActions.start(props.snapshot.config.id)
    else if (kind === "stop") await serviceActions.stop(props.snapshot.config.id)
    else await serviceActions.restart(props.snapshot.config.id)
  } catch (e) {
    logs.push(
      props.snapshot.config.id,
      "error",
      t("app.actionFailed", { action: actionLabel(kind), error: tError(e) }),
    )
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <article
    data-parity="card"
    class="group flex min-h-[150px] cursor-pointer flex-col justify-between overflow-hidden rounded-[10px] border-[0.5px] border-hairline bg-card-bg p-4 transition-[box-shadow,border-color] duration-150 hover:border-hairline-strong hover:shadow-[var(--nt-shadow-card-hover)] focus-visible:border-hairline-strong focus-visible:shadow-[var(--nt-shadow-card-hover)] focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
    :class="[
      transitioning ? 'vt-project-card' : '',
      selected ? 'is-selected' : '',
    ]"
    :aria-label="t('card.openDetail', { name: snapshot.config.name })"
    @click="onClick"
    @contextmenu.prevent.stop="emit('menu', { x: $event.clientX, y: $event.clientY })"
  >
    <!-- Card: hairline border + no shadow at rest, hover only adds shadow and
         deepens the border (no lift). Stack/tag chips are removed from dense
         grids as an anti-pattern (the detail page and sidebar carry them).
         Single click opens detail (the button row is .stop-isolated, no
         conflict); Enter/Space open detail only when the card itself is
         focused (the .self guard: keys bubbling from inner buttons must not
         be hijacked, otherwise the keyboard can't start/stop the service).
         Equal-height grid cells: the grid stretches to row height and
         justify-between keeps the button row pinned to the bottom. No
         comments before the template root — dev compilation keeps the
         comment node, making the component a fragment and breaking
         test-utils' event dispatch on the root element -->
    <!-- Upper half: title + status (dot + text) / note / fields -->
    <div>
      <div class="mb-3 flex items-start justify-between gap-2">
        <div data-parity="card-title" class="truncate text-[14px] font-semibold text-ink" :title="snapshot.config.path">
          {{ snapshot.config.name }}
        </div>
        <StatusBadge dense :status="snapshot.state.status" :booting="booting" />
      </div>
      <!-- Note: optional plain-language purpose slot under the title (error messages live in the bottom action row) -->
      <div
        v-if="snapshot.config.note"
        class="mb-2 truncate text-[11px] leading-[16px] text-ink-muted"
        :title="snapshot.config.note"
      >
        {{ snapshot.config.note }}
      </div>

      <!-- Port / path: rows hide entirely when empty, no placeholders.
           Uptime sits at the right end of the action row (a dedicated field
           row would make running cards taller than stopped ones) -->
      <div class="space-y-1 text-[12px] text-ink-secondary">
        <div v-if="port" class="flex items-center gap-2">
          <span class="w-8 shrink-0">{{ t("card.port") }}</span>
          <span class="truncate font-mono text-[11.5px] font-semibold text-ink">{{ port }}</span>
        </div>
        <div class="flex items-start gap-2">
          <span class="w-8 shrink-0">{{ t("card.path") }}</span>
          <span
            class="truncate font-mono text-[11.5px] leading-relaxed text-ink-secondary"
            :title="snapshot.config.path"
          >
            {{ tildePath(snapshot.config.path) }}
          </span>
        </div>
      </div>
    </div>

    <!-- Lower half: action row (neutral solid start/stop button: gray base,
         icon follows color, status coloring forbidden). Region keyboard
         model: the gallery container is the only Tab stop; card buttons are
         tabindex=-1 (clicks still work) — keyboard path = arrow-select +
         Enter into detail -->
    <div class="flex items-center gap-2 pt-2.5">
      <template v-if="snapshot.state.status === 'starting'">
        <!-- A stop escape hatch exists while starting too: no need to enter detail when stuck on "starting"; stopping is reversible, so the neutral color doesn't read as destructive -->
        <button
          type="button"
          class="control-btn"
          :disabled="busy"
          :title="t('common.stop')"
          tabindex="-1"
          @click.stop="runAction('stop')"
        >
          <Loader2 v-if="busy" class="h-3.5 w-3.5 animate-spin" />
          <Square v-else class="h-3.5 w-3.5" />
        </button>
        <span class="flex items-center gap-1.5 text-[12px] font-medium text-status-warning-deep">
          <Loader2 class="h-4 w-4 animate-spin" /> {{ t("status.bootingVerb") }}
        </span>
      </template>
      <template v-else-if="snapshot.state.status === 'running'">
        <!-- Stopping is always reversible (just press start again), neutral color; red is reserved for deletion -->
        <button
          type="button"
          class="control-btn"
          :disabled="busy"
          :title="t('common.stop')"
          tabindex="-1"
          @click.stop="runAction('stop')"
        >
          <Loader2 v-if="busy" class="h-3.5 w-3.5 animate-spin" />
          <Square v-else class="h-3.5 w-3.5" />
        </button>
        <span
          v-if="booting"
          class="flex items-center gap-1.5 text-[12px] font-medium text-status-warning-deep"
        >
          <Loader2 class="h-4 w-4 animate-spin" /> {{ t("status.bootingVerb") }}
        </span>
        <button
          v-else-if="snapshot.config.url && !snapshot.config.no_ui"
          type="button"
          tabindex="-1"
          class="flex h-[30px] shrink-0 items-center gap-1.5 rounded-[8px] border-[0.5px] border-hairline bg-fill px-3 text-[12px] font-medium text-ink-secondary transition-colors hover:bg-fill-hover hover:text-ink"
          @click.stop="handleOpenUrl"
        >
          <ExternalLink class="h-3.5 w-3.5" /> {{ t("card.visit") }}
        </button>
      </template>
      <template v-else-if="snapshot.state.status === 'error'">
        <!-- Error state: retry button (via restart to clear the leftover
             waiter) + a short plain-language attribution on the same row,
             truncated to one line, full text on hover, click opens the
             detail logs -->
        <button
          type="button"
          class="control-btn"
          :disabled="busy"
          :title="t('card.retry')"
          tabindex="-1"
          @click.stop="runAction('restart')"
        >
          <Loader2 v-if="busy" class="h-3.5 w-3.5 animate-spin" />
          <Play v-else class="h-3.5 w-3.5" />
        </button>
        <span
          v-if="failText"
          class="min-w-0 flex-1 cursor-pointer truncate text-[11px] text-status-error-deep"
          :title="failText"
          @click.stop="emit('open')"
        >
          {{ t("common.startFailedPrefix", { message: failText }) }}
        </span>
      </template>
      <template v-else>
        <button
          type="button"
          class="control-btn"
          :disabled="busy"
          :title="t('common.start')"
          tabindex="-1"
          @click.stop="runAction('start')"
        >
          <Loader2 v-if="busy" class="h-3.5 w-3.5 animate-spin" />
          <Play v-else class="h-3.5 w-3.5" />
        </button>
      </template>
      <!-- Uptime: right end of the action row (only while running), same color as list rows (deep variant) -->
      <span
        v-if="uptime"
        class="ml-auto shrink-0 font-mono text-[11.5px] font-semibold text-status-running-deep"
        :title="t('detail.uptime')"
      >
        {{ uptime }}
      </span>
    </div>
  </article>
</template>
