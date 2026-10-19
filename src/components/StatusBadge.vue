<script setup lang="ts">
import { computed } from "vue"
import { statusLabel, t } from "@/lib/i18n"
import type { ServiceStatus } from "@/lib/types"

/**
 * Status display:
 * - Pill (default): detail header only — status is the page's primary
 *   information there and pill emphasis is allowed;
 * - Dense: cards/dense lists use "color dot + text", no background fill, no
 *   attention grabbing.
 * booting (the 3s display window for running) renders as starting; the dot
 * pulse stays.
 */
const props = defineProps<{
  status: ServiceStatus
  /** running within the boot display window still renders as "starting" */
  booting?: boolean
  /** Dense form: color dot + text (no pill background), for cards/lists */
  dense?: boolean
}>()

const view = computed(() => {
  if (props.booting || props.status === "starting") {
    return {
      label: props.booting ? t("status.booting") : statusLabel("starting"),
      badge: "bg-status-warning/10 text-status-warning-deep",
      denseText: "text-status-warning-deep",
      dot: "bg-status-warning",
      pulse: true,
    }
  }
  switch (props.status) {
    case "running":
      return {
        label: statusLabel("running"),
        badge: "bg-status-running/10 text-status-running-deep",
        denseText: "text-status-running-deep",
        dot: "bg-status-running",
        pulse: false,
      }
    case "error":
      return {
        label: statusLabel("error"),
        badge: "bg-status-error/10 text-status-error-deep",
        denseText: "text-status-error-deep",
        dot: "bg-status-error",
        pulse: false,
      }
    default:
      return {
        label: statusLabel("stopped"),
        badge: "bg-status-stopped/10 text-ink-secondary",
        denseText: "text-ink-muted",
        dot: "bg-status-stopped",
        pulse: false,
      }
  }
})
</script>

<template>
  <!-- aria-live: status changes (crash/recovery) are perceivable to screen readers -->
  <span
    v-if="dense"
    class="inline-flex shrink-0 items-center gap-[5px] text-[11px] font-medium"
    :class="view.denseText"
    aria-live="polite"
  >
    <span
      class="h-[7px] w-[7px] rounded-full"
      :class="[view.dot, view.pulse ? 'badge-dot-pulse' : '']"
    />
    {{ view.label }}
  </span>
  <span
    v-else
    class="inline-flex shrink-0 items-center gap-[6px] rounded-full py-[4px] pl-[8px] pr-[10px] text-[12.5px] font-semibold"
    :class="view.badge"
    aria-live="polite"
  >
    <span
      class="h-[7px] w-[7px] rounded-full"
      :class="[view.dot, view.pulse ? 'badge-dot-pulse' : '']"
    />
    {{ view.label }}
  </span>
</template>
