<script setup lang="ts">
import { computed } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import { t } from "@/lib/i18n"
import type { LiveDetail, ServiceSnapshot } from "@/lib/types"

/**
 * 详情右栏「访问体检」卡（detail-optimization 原型）：主数值（可访问/无响应/
 * 未运行）+ 次级详情（HTTP 状态 · 延迟 / 失败原因）+ 最近 12 次探活的分段条。
 * 数据由 ServiceDetail 单点轮询 live_detail 注入，组件纯渲染。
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

/** 三态主数值：可访问（最近一次 ok）/ 无响应（最近一次失败）/ 未运行；
 *  No UI（无界面服务）整档不出探活（引擎跳过探测），显示未配置 */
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

/** 分段着色：ok 绿；HTTP 层失败琥珀（服务在应答）；连接层失败红 */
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
    <!-- 主数值不折行（shrink-0 + nowrap）；副文本单行截断——长错误换行会打出
         破碎的 mono 块（2026-10-12 用户截图两连拒），完整内容走 hover 气泡
         （WKWebView 无原生 title）。tip 挂行容器：截断的 overflow:hidden 会
         裁掉元素自身的伪元素；卡片贴窗右缘，用 nt-tip-end 向左展开 -->
    <div
      class="flex items-baseline gap-2"
      :class="main.sub ? 'nt-tip nt-tip-end' : ''"
      :data-tip="main.sub || undefined"
    >
      <span
        class="flex shrink-0 items-center gap-1.5 whitespace-nowrap text-[17px] font-semibold leading-tight"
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
      <span v-if="main.sub" class="min-w-0 truncate font-mono text-[12px] text-ink-muted">{{
        main.sub
      }}</span>
    </div>
    <!-- 分段条：每段一次探活（旧→新）；未运行时整条灰轨（诚实的空仪表） -->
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
