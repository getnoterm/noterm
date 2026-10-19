<script setup lang="ts">
import { Info } from "@lucide/vue"

/**
 * Info icon (ⓘ) beside a title: hover pops a dark tooltip, replacing
 * web-style long subtitle copy. Bubble visuals and interactions go through
 * the global .nt-tip (style.css) — the same language as the detail
 * check-card headers and strip-cell/tree-row hovers; this component only
 * owns the icon form.
 *
 * end: the bubble opens to the left (.nt-tip-end). For panels hugging the
 * window's right edge — rail card headers have less than 240px to the
 * right, and a left-anchored bubble gets clipped by the window edge
 * (verified by screenshot); form-field tips all sit at the left edge and
 * keep the default lower-right opening.
 */
withDefaults(defineProps<{ text: string; end?: boolean }>(), { end: false })
</script>

<template>
  <span
    class="nt-tip inline-flex cursor-help align-middle"
    :class="{ 'nt-tip-end': end }"
    role="img"
    :aria-label="text"
    :data-tip="text"
  >
    <Info class="h-3.5 w-3.5 text-ink-muted transition-colors hover:text-ink-secondary" />
  </span>
</template>
