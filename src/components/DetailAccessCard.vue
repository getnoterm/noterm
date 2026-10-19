<script setup lang="ts">
import { computed } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import { t } from "@/lib/i18n"
import type { LiveDetail, ServiceSnapshot } from "@/lib/types"

/**
 * "Access check" card in the detail right rail: main value (reachable / no
 * response / not running) + secondary detail (HTTP status · latency / failure
 * reason) + a segmented bar of the last 12 probes. Data is injected by
 * ServiceDetail's single-point live_detail poll; this component only renders.
 */

const props = defineProps<{ snapshot: ServiceSnapshot; live: LiveDetail | null }>()

const running = computed(() => props.snapshot.state.status === "running")
const noUi = computed(() => props.snapshot.config.no_ui === true)

const probes = computed(() => props.live?.probes ?? [])
const segments = computed(() => probes.value.slice(-12))
const latest = computed(() => {
  const p = probes.value
  return p.length > 0 ? p[p.length - 1] : null
})

/** Three-state main value: reachable (last probe ok) / no response (last
 *  probe failed) / not running; No UI services are never probed (the engine
 *  skips detection) and show "not configured" */
const main = computed(() => {
  if (noUi.value) {
    return { label: t("detail.noUi"), sub: t("detail.noChecks"), tone: "down" as const }
  }
  if (!running.value) {
    return { label: t("detail.notRunning"), sub: t("detail.noChecks"), tone: "down" as const }
  }
  if (!latest.value)
    return { label: t("detail.pillHealthyShort"), sub: t("detail.noChecks"), tone: "ok" as const }
  if (latest.value.ok) {
    return {
      label: t("detail.reachable"),
      sub: `HTTP ${latest.value.status ?? 200} · ${latest.value.latency_ms} ms`,
      tone: "ok" as const,
    }
  }
  return {
    label: t("detail.notResponding"),
    sub: latest.value.status != null ? `HTTP ${latest.value.status}` : (latest.value.error ?? ""),
    tone: "warn" as const,
  }
})

/** Segment colors: ok green; HTTP-layer failure amber (the service is answering); connection-layer failure red */
function segClass(ok: boolean, status?: number): string {
  if (ok) return "bg-status-running"
  return status != null ? "bg-status-warning" : "bg-status-error"
}

const failCount = computed(() => segments.value.filter((p) => !p.ok).length)

function segTitle(p: { ok: boolean; status?: number; latency_ms: number; error?: string }): string {
  return p.ok
    ? `HTTP ${p.status} · ${p.latency_ms} ms`
    : p.status != null
      ? `HTTP ${p.status}`
      : (p.error ?? "")
}
</script>

<template>
  <section class="dcard">
    <h3 class="mb-2.5 flex items-center gap-1.5 text-[12.5px] font-semibold text-ink">
      {{ t("detail.accessCheck") }}
      <InfoTip :text="t('detail.accessTip')" />
    </h3>
    <!-- Main value on its own line; the explanation drops to the next line
         and wraps when long (never truncated) — inline truncation in the
         narrow right-rail card loses information; wrapping is the honest
         presentation -->
    <div>
      <span
        class="flex items-center gap-1.5 whitespace-nowrap text-[17px] font-semibold leading-tight"
        :class="
          main.tone === 'ok'
            ? 'text-status-running-deep'
            : main.tone === 'warn'
              ? 'text-status-warning-deep'
              : 'text-ink-muted'
        "
      >
        <span
          class="h-2 w-2 shrink-0 rounded-full"
          :class="
            main.tone === 'ok'
              ? 'bg-status-running'
              : main.tone === 'warn'
                ? 'bg-status-warning'
                : 'bg-ink-muted opacity-50'
          "
          aria-hidden="true"
        />
        {{ main.label }}
      </span>
      <span
        v-if="main.sub"
        class="mt-0.5 block break-words font-mono text-[12px] text-ink-muted"
        >{{ main.sub }}</span
      >
    </div>
    <!-- Segment bar: one segment per probe (old → new); when not running the whole track is gray (an honest empty gauge) -->
    <div class="mt-3 flex h-[5px] gap-[3px]" role="img" :aria-label="t('detail.accessCheck')">
      <template v-if="segments.length > 0">
        <span
          v-for="(p, i) in segments"
          :key="i"
          class="h-full flex-1 rounded-[3px]"
          :class="segClass(p.ok, p.status)"
          :title="segTitle(p)"
        />
      </template>
      <template v-else>
        <span
          v-for="i in 12"
          :key="i"
          class="h-full flex-1 rounded-[3px] bg-fill"
          aria-hidden="true"
        />
      </template>
    </div>
    <p class="mt-1.5 text-[11px] text-ink-muted">
      <template v-if="running && failCount > 0">
        {{ t("detail.accessFails", { n: failCount }) }} ·
      </template>
      {{ t("detail.accessCadence") }}
    </p>
  </section>
</template>
