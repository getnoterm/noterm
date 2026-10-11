<script setup lang="ts">
import { computed, ref } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import { t } from "@/lib/i18n"
import type { LiveDetail, ServiceSnapshot } from "@/lib/types"

/**
 * 详情右栏「资源」卡（detail-optimization 原型）：CPU / 内存大数字 + 60 秒
 * 面积折线 + 内存按进程占比横条 + 进程树折叠。图表用 accent 色阶——
 * 绿/红/琥珀只留给状态语义（v5 铁律在此的延伸）。数据由 ServiceDetail
 * 单点轮询注入；未运行时整卡降透明（诚实：没有活进程可测）。
 */

const props = defineProps<{ snapshot: ServiceSnapshot; live: LiveDetail | null }>()

const running = computed(() => props.snapshot.state.status === "running")

const samples = computed(() => props.live?.metrics ?? [])
const latest = computed(() => {
  const s = samples.value
  return s.length > 0 ? s[s.length - 1] : null
})
const peakCpu = computed(() => {
  const s = samples.value
  return s.length > 0 ? Math.max(...s.map((x) => x.cpu_percent)) : null
})

function formatMem(bytes: number): string {
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`
  return `${Math.max(1, Math.round(bytes / (1024 * 1024)))} MB`
}

/** 60s 折线通用形状（viewBox 150×44）：x 均布、y 按窗口内相对高度
 *  （0 面积比绝对标度诚实——闲置就是贴底线） */
function sparkline(values: number[]): { line: string; area: string; ys: number[] } | null {
  if (values.length < 2) return null
  const max = Math.max(...values, 1e-9)
  const step = 150 / (values.length - 1)
  const ys = values.map((v) => 44 - (v / max) * 40 - 2)
  const pts = ys.map((y, i) => `${(i * step).toFixed(1)},${y.toFixed(1)}`)
  return { line: `M${pts.join("L")}`, area: `M0,44L${pts.join("L")}L150,44Z`, ys }
}

const memChart = computed(() => sparkline(samples.value.slice(-20).map((x) => x.mem_bytes)))

/** CPU 折线 + 峰值点坐标（峰值圆点是突发负载的定位标记，原型同款） */
const cpuChart = computed(() => {
  const win = samples.value.slice(-20)
  const shape = sparkline(win.map((x) => x.cpu_percent + 0.05))
  if (!shape) return null
  let peakIdx = 0
  win.forEach((x, i) => {
    if (x.cpu_percent > win[peakIdx].cpu_percent) peakIdx = i
  })
  const step = 150 / (win.length - 1)
  return {
    line: shape.line,
    peakX: +(peakIdx * step).toFixed(1),
    peakY: +shape.ys[peakIdx].toFixed(1),
  }
})

/** 内存按进程：按占用降序取前 5，accent 色阶逐档变淡 */
const memByProc = computed(() => {
  const rows = [...(props.live?.processes ?? [])]
    .sort((a, b) => b.mem_bytes - a.mem_bytes)
    .slice(0, 5)
  const shades = [
    "bg-accent",
    "bg-accent opacity-60",
    "bg-accent opacity-35",
    "bg-accent opacity-20",
    "bg-accent opacity-10",
  ]
  return rows.map((r, i) => ({ name: r.name, mem: r.mem_bytes, cls: shades[i] }))
})

const treeOpen = ref(false)
const procRows = computed(() => props.live?.processes ?? [])
</script>

<template>
  <section
    class="dcard"
    :class="running ? '' : 'opacity-40'"
    :aria-disabled="!running"
  >
    <h3 class="mb-1 flex items-center gap-1.5 text-[12.5px] font-semibold text-ink">
      {{ t("detail.resources") }}
      <InfoTip :text="t('detail.resourcesTip')" />
    </h3>
    <!-- 指标行（原型结构）：标签在上、大值在下，图占行右——CPU 与 Memory 同构；
         首行无 hairline（原型 .ch+.row 规则：卡头下不压分隔线） -->
    <div class="flex items-center justify-between gap-3 py-2.5">
      <div class="flex flex-col">
        <span class="text-[12px] text-ink-secondary">{{ t("detail.cpu") }}</span>
        <span class="flex items-baseline gap-1">
          <span class="font-mono text-[24px] leading-[1.25] font-semibold tracking-tight text-ink">
            {{ latest ? latest.cpu_percent.toFixed(1) : "—" }}
          </span>
          <span class="text-[13px] text-ink-muted">%</span>
          <span v-if="peakCpu != null" class="ml-1 text-[11px] text-ink-muted">
            {{ t("detail.peak", { v: `${peakCpu.toFixed(1)}%` }) }}
          </span>
        </span>
      </div>
      <!-- CPU 60s 折线 + 峰值点（accent 单色：图表不用状态色） -->
      <svg
        v-if="cpuChart"
        viewBox="0 0 150 44"
        class="h-[44px] w-[130px] shrink-0 overflow-visible"
        aria-hidden="true"
      >
        <path :d="cpuChart.line" fill="none" stroke="var(--nt-accent)" stroke-width="1.5" />
        <circle :cx="cpuChart.peakX" :cy="cpuChart.peakY" r="2.5" fill="var(--nt-accent)" />
      </svg>
    </div>
    <div class="flex items-center justify-between gap-3 border-t-[0.5px] border-hairline py-2.5">
      <div class="flex flex-col">
        <span class="text-[12px] text-ink-secondary">{{ t("detail.memory") }}</span>
        <span class="flex items-baseline gap-1">
          <span class="font-mono text-[24px] leading-[1.25] font-semibold tracking-tight text-ink">
            {{ latest ? formatMem(latest.mem_bytes).split(" ")[0] : "—" }}
          </span>
          <span class="text-[13px] text-ink-muted">
            {{ latest ? formatMem(latest.mem_bytes).split(" ")[1] : "" }}
          </span>
        </span>
      </div>
      <svg
        v-if="memChart"
        viewBox="0 0 150 44"
        class="h-[44px] w-[130px] shrink-0 overflow-visible"
        aria-hidden="true"
      >
        <path :d="memChart.area" fill="var(--nt-accent-wash)" />
        <path :d="memChart.line" fill="none" stroke="var(--nt-accent)" stroke-width="1.5" />
      </svg>
    </div>
    <p class="text-right text-[11px] text-ink-muted">{{ t("detail.last60s") }}</p>

    <template v-if="memByProc.length > 0">
      <h4 class="mb-2 mt-4 text-[12px] text-ink-secondary">{{ t("detail.memByProcess") }}</h4>
      <div class="flex h-2 gap-[2px]">
        <span
          v-for="p in memByProc"
          :key="p.name"
          class="h-full rounded-[3px]"
          :class="p.cls"
          :style="{ flex: Math.max(1, Math.round(p.mem / (1024 * 1024))) }"
          :title="`${p.name} · ${formatMem(p.mem)}`"
        />
      </div>
      <ul class="mt-2.5">
        <li
          v-for="p in memByProc"
          :key="`lg-${p.name}`"
          class="flex items-center gap-2 py-[3px] text-[12.5px]"
        >
          <span class="h-2 w-2 shrink-0 rounded-full bg-accent opacity-60" aria-hidden="true" />
          <span class="min-w-0 flex-1 truncate font-mono text-[12px] text-ink">{{ p.name }}</span>
          <span class="shrink-0 font-mono text-[12px] text-ink-muted">{{ formatMem(p.mem) }}</span>
        </li>
      </ul>
    </template>

    <button
      v-if="procRows.length > 0"
      type="button"
      class="mt-2.5 text-[12px] font-medium text-ink-muted transition-colors hover:text-ink"
      :aria-expanded="treeOpen"
      @click="treeOpen = !treeOpen"
    >
      {{ treeOpen ? t("detail.hideTree") : t("detail.showTree") }}
    </button>
    <div
      v-if="treeOpen && procRows.length > 0"
      class="mt-2.5 border-t-[0.5px] border-hairline pt-1.5 font-mono text-[12px]"
    >
      <div
        class="grid grid-cols-[1fr_54px_64px] items-baseline py-[3px] font-sans text-[11px] font-medium text-ink-muted"
      >
        <span>{{ t("detail.treeProcess") }}</span>
        <span class="text-right">CPU</span>
        <span class="text-right">{{ t("detail.memory") }}</span>
      </div>
      <div
        v-for="r in procRows"
        :key="r.pid"
        class="grid grid-cols-[1fr_54px_64px] items-baseline py-[3px] tabular-nums"
        :style="{ paddingLeft: `${r.depth * 14}px` }"
      >
        <span class="truncate text-ink">{{ r.name }}</span>
        <span class="text-right text-ink-muted">{{ r.cpu_percent.toFixed(1) }}%</span>
        <span class="text-right text-ink-muted">{{ formatMem(r.mem_bytes) }}</span>
      </div>
    </div>
  </section>
</template>
