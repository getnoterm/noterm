<script setup lang="ts">
import { computed, ref } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import { locale, t } from "@/lib/i18n"
import type { AuditActor, AuditEvent } from "@/lib/types"

/**
 * "Activity" card: who, when, did what. Lives in the left column rather than
 * a full-width band (reading weight sits on configuration and runtime facts;
 * activity is an appendix; in the narrow column entries wrap to two lines:
 * top = time + source + action, bottom = detail). The api/mcp source badges
 * are Agent channels — the blue fill is product-differentiating information
 * and doesn't share the gray of GUI/System.
 */

interface Props {
  events: AuditEvent[]
}

const props = defineProps<Props>()

const COLLAPSED = 8
const expanded = ref(false)

const sorted = computed(() => [...props.events].sort((a, b) => b.ts_ms - a.ts_ms))
const shown = computed(() => (expanded.value ? sorted.value : sorted.value.slice(0, COLLAPSED)))
const hiddenCount = computed(() =>
  expanded.value ? 0 : Math.max(0, sorted.value.length - COLLAPSED),
)

/** Date grouping (new → old); today/yesterday in plain words, the rest as
 *  MM/DD. Intl language follows the App locale ref (read inside the computed,
 *  so switching language regroups — zh-CN/en-US each keep their own
 *  conventions) */
const groups = computed(() => {
  const out: { label: string; items: AuditEvent[] }[] = []
  const fmt = new Intl.DateTimeFormat(locale.value === "en" ? "en-US" : "zh-CN", {
    month: "numeric",
    day: "numeric",
  })
  const dayKey = (ts: number) => new Date(ts).toDateString()
  const today = new Date().toDateString()
  const yesterday = new Date(Date.now() - 86_400_000).toDateString()
  for (const ev of shown.value) {
    const key = dayKey(ev.ts_ms)
    const label =
      key === today
        ? t("detail.today")
        : key === yesterday
          ? t("detail.yesterday")
          : fmt.format(new Date(ev.ts_ms))
    const last = out[out.length - 1]
    if (last && last.label === label) last.items.push(ev)
    else out.push({ label, items: [ev] })
  }
  return out
})

function timeOf(ts: number): string {
  // 24-hour clock: the narrow time column (38px) can't fit en-US's default
  // 12-hour " PM" suffix — it would crowd into the source badge (verified by
  // screenshot); h23 is compact and unambiguous in both languages
  return new Date(ts).toLocaleTimeString(locale.value === "en" ? "en-US" : "zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  })
}

/** Source badge: gui=interface, system=system (neutral gray); api/mcp are Agent channels (blue) */
function sourceOf(actor: AuditActor): { label: string; agent: boolean } {
  switch (actor) {
    case "gui":
      return { label: t("detail.srcGui"), agent: false }
    case "system":
      return { label: t("detail.srcSystem"), agent: false }
    case "api":
      return { label: "API", agent: true }
    case "mcp":
      return { label: "MCP", agent: true }
  }
}

function actionLabel(action: string): string {
  const map: Record<string, string> = {
    start: t("detail.actStart"),
    stop: t("detail.actStop"),
    restart: t("detail.actRestart"),
    crash: t("detail.actCrash"),
    exit: t("detail.actExit"),
    learn_url: t("detail.actLearnUrl"),
    adopt: t("detail.actAdopt"),
  }
  return map[action] ?? action
}
</script>

<template>
  <section class="dcard">
    <h3 class="mb-1 flex items-center gap-1.5 text-[12.5px] font-semibold text-ink">
      {{ t("detail.activity") }}
      <InfoTip :text="t('detail.activityTip')" />
    </h3>
    <p v-if="sorted.length === 0" class="py-3 text-[12.5px] text-ink-muted">
      {{ t("detail.noActivity") }}
    </p>
    <div v-for="g in groups" :key="g.label">
      <p class="mb-0.5 mt-2.5 text-[11px] font-semibold text-ink-muted first:mt-0">
        {{ g.label }}
      </p>
      <div
        v-for="ev in g.items"
        :key="`${ev.ts_ms}-${ev.action}`"
        class="grid grid-cols-[38px_1fr] items-baseline gap-x-2 gap-y-0.5 py-[3px]"
      >
        <span class="whitespace-nowrap font-mono text-[11px] tabular-nums text-ink-muted">
          {{ timeOf(ev.ts_ms) }}
        </span>
        <span class="flex min-w-0 flex-wrap items-center gap-1.5">
          <span
            class="shrink-0 rounded-[5px] px-[7px] text-[11px] font-medium leading-[18px]"
            :class="
              sourceOf(ev.actor).agent
                ? 'bg-accent-wash text-accent'
                : 'bg-fill-hover text-ink-muted'
            "
          >
            {{ sourceOf(ev.actor).label }}
          </span>
          <span class="text-[12.5px] text-ink">{{ actionLabel(ev.action) }}</span>
          <span
            v-if="ev.detail"
            class="min-w-0 truncate font-mono text-[11.5px] text-ink-muted"
            :title="ev.detail"
          >
            {{ ev.detail }}
          </span>
        </span>
      </div>
    </div>
    <button
      v-if="hiddenCount > 0"
      type="button"
      class="mt-2 text-[12.5px] font-medium text-ink-muted transition-colors hover:text-ink"
      @click="expanded = true"
    >
      {{ t("detail.showEarlier", { n: hiddenCount }) }}
    </button>
  </section>
</template>
