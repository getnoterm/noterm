<script setup lang="ts">
import { computed } from "vue"
import { statusLabel, t } from "@/lib/i18n"
import type { ServiceStatus } from "@/lib/types"

/**
 * 状态展示（v5 §6）：
 * - 胶囊（默认）：详情页头专用——那里状态是页面第一信息，允许 pill 强调；
 * - 密集（dense）：卡片/密集列表用「色点 + 文字」，不吃底色、不抢视线。
 * booting（running 的 3s 展示窗口）按启动中呈现；dot 脉冲保留。
 */
const props = defineProps<{
  status: ServiceStatus
  /** 启动展示窗口内的 running 仍按"启动中"呈现 */
  booting?: boolean
  /** 密集形态：色点 + 文字（无胶囊底），卡片/列表用 */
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
  <!-- aria-live：状态变化（崩溃/恢复）对读屏可感知 -->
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
