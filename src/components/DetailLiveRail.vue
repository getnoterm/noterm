<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue"
import InfoTip from "@/components/InfoTip.vue"
import { api } from "@/lib/commands"
import { t } from "@/lib/i18n"
import type { AuditActor, AuditEvent, LiveDetail, ProbeRecord, ServiceSnapshot } from "@/lib/types"

/**
 * 详情页右栏「实时体检」（v5 project-detail-live-rail.html 提案稿的实现）。
 * 三块内嵌面板：访问体检（探活）/ 资源·进程树 / 动态（审计+状态流水）。
 *
 * 数据管线与日志同款：历史归引擎环所有，挂载即回填完整曲线（无热身平线），
 * 之后 3s 轮询同一命令增量；切页签/返回画廊销毁重建都不丢数据。
 * 组件只做渲染，不持有任何跨挂载状态。
 */

const props = defineProps<{ snapshot: ServiceSnapshot }>()

const live = ref<LiveDetail | null>(null)
let timer: ReturnType<typeof setInterval> | null = null

async function refresh() {
  try {
    live.value = await api.liveDetail(props.snapshot.config.id)
  } catch {
    /* 项目刚被删除等瞬态：下一轮轮询自愈，面板保持旧值不闪 */
  }
}

onMounted(() => {
  void refresh()
  timer = setInterval(() => void refresh(), 3000)
})

onBeforeUnmount(() => {
  if (timer) clearInterval(timer)
})

watch(
  () => props.snapshot.config.id,
  () => {
    live.value = null
    void refresh()
  },
)

const running = computed(() => props.snapshot.state.status === "running")
const url = computed(() => props.snapshot.config.url ?? null)

// ---------- 访问体检 ----------

const latestProbe = computed(() => {
  const probes = live.value?.probes ?? []
  return probes.length > 0 ? probes[probes.length - 1] : null
})

/** 探活条带：最多 12 格（引擎环容量），旧→新 */
const probeStrip = computed(() => {
  const probes = live.value?.probes ?? []
  return probes.slice(-12)
})

const probeFailCount = computed(() => probeStrip.value.filter((p) => !p.ok).length)

function probeTitle(p: ProbeRecord): string {
  if (p.ok) return `${p.status} · ${p.latency_ms} ms`
  return p.status ? String(p.status) : (p.error ?? "")
}

// ---------- 资源·进程树 ----------

const samples = computed(() => live.value?.metrics ?? [])
const latestSample = computed(() => {
  const s = samples.value
  return s.length > 0 ? s[s.length - 1] : null
})
const procRows = computed(() => live.value?.processes ?? [])

/** 卡片 tip：解释性文案收进标题后的 ⓘ（悬停可见），不常驻占行 */
const resourceTip = computed(() => {
  const base = t("detail.railResourceHint")
  return procRows.value.length > 0
    ? `${base} · ${t("detail.railTreeCount", { n: procRows.value.length })}`
    : base
})

/** 内存字节数 → 展示（193 MB / 1.2 GB） */
function formatMem(bytes: number): string {
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`
  return `${Math.max(1, Math.round(bytes / (1024 * 1024)))} MB`
}

// 资源占用是「稀疏突发」信号（空闲为主、编译时冲高两秒），连续波形在 0-100%
// 定标下对闲置服务永远是贴底死线。改为强度条带（每采样一竖格、按占用分档
// 着色）+ 峰值数字：闲置时整条安静（诚实），突发一格亮出且峰值可查——
// 与访问体检的探活条同款视觉语言
type CpuColumn = { ts_ms: number; cpu: number; cls: string }

/** CPU 分档着色：<5% 空闲不著色（底下连续灰轨道承担“空仪表”的视觉，
 *  闲置时是一整条安静的轨道而非碎虚线）、5–20 / 20–50 / ≥50 逐级加重 */
function cpuBucket(cpu: number): string {
  if (cpu >= 50) return "bg-accent"
  if (cpu >= 20) return "bg-accent opacity-60"
  if (cpu >= 5) return "bg-accent opacity-30"
  return "bg-transparent"
}

const cpuStrip = computed<CpuColumn[]>(() =>
  samples.value.map((s) => ({ ts_ms: s.ts_ms, cpu: s.cpu_percent, cls: cpuBucket(s.cpu_percent) })),
)

/** 窗口峰值：对突发型负载，这是最有信息量的一个数 */
const peakCpu = computed(() => {
  const s = samples.value
  if (s.length === 0) return null
  return Math.max(...s.map((x) => x.cpu_percent))
})

/** 窗口内内存增量：变化 ≥1MB 才显示（闲置服务常为零） */
const memDelta = computed(() => {
  const s = samples.value
  if (s.length < 2) return null
  const d = s[s.length - 1].mem_bytes - s[0].mem_bytes
  if (Math.abs(d) < 1024 * 1024) return null
  const mb = Math.max(1, Math.round(Math.abs(d) / (1024 * 1024)))
  return `${d > 0 ? "↑" : "↓"} ${mb} MB`
})

function cpuColumnTitle(col: CpuColumn): string {
  return `${eventTime(col.ts_ms)} · ${col.cpu.toFixed(1)}%`
}

// ---------- 动态 ----------

const VISIBLE_EVENTS = 3
const eventsExpanded = ref(false)
const allEvents = computed(() => live.value?.events ?? [])
const shownEvents = computed(() =>
  eventsExpanded.value ? allEvents.value : allEvents.value.slice(-VISIBLE_EVENTS),
)
const hiddenEventCount = computed(() => Math.max(0, allEvents.value.length - VISIBLE_EVENTS))

const ACTOR_KEYS: Record<AuditActor, "actorGui" | "actorApi" | "actorMcp" | "actorSystem"> = {
  gui: "actorGui",
  api: "actorApi",
  mcp: "actorMcp",
  system: "actorSystem",
}

const ACTION_KEYS = {
  start: "actionStart",
  stop: "actionStop",
  restart: "actionRestart",
  crash: "actionCrash",
  exit: "actionExit",
  learn_url: "actionLearnUrl",
  adopt: "actionAdopt",
} as const

function actorLabel(actor: AuditActor): string {
  return t(`detail.${ACTOR_KEYS[actor]}`)
}

function actionLabel(event: AuditEvent): string {
  return t(`detail.${ACTION_KEYS[event.action]}`)
}

/** 同日 HH:MM:SS，跨日 MM-DD HH:MM（时间线是概览，不重复日期全貌） */
function eventTime(tsMs: number): string {
  const d = new Date(tsMs)
  const pad = (n: number) => String(n).padStart(2, "0")
  const now = new Date()
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate()
  if (sameDay) return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`
}
</script>

<template>
  <div class="flex w-[410px] min-w-0 shrink-0 flex-col gap-3">
    <!-- ① 访问体检 -->
    <section class="rounded-[12px] border-[0.5px] border-hairline bg-panel-bg px-4 py-3">
      <div class="mb-2 flex items-center gap-1.5">
        <h3 class="text-[12px] font-semibold text-ink-muted">{{ t("detail.railProbe") }}</h3>
        <InfoTip :text="t('detail.railProbeHint')" end />
      </div>
      <template v-if="url && running">
        <div class="flex items-center gap-2.5">
          <span
            class="h-2 w-2 shrink-0 rounded-full"
            :class="latestProbe ? (latestProbe.ok ? 'bg-status-running' : 'bg-status-warning') : 'bg-status-stopped'"
          />
          <span class="text-[13.5px] font-semibold text-ink">
            {{
              latestProbe
                ? latestProbe.status
                  ? latestProbe.status
                  : latestProbe.error
                : t("detail.railIdle")
            }}
          </span>
          <span v-if="latestProbe" class="font-mono text-[12px] text-ink-secondary">
            {{ latestProbe.latency_ms }} ms
          </span>
        </div>
        <div class="mt-1 truncate font-mono text-[11px] text-ink-muted">{{ url }}</div>
        <div v-if="probeStrip.length > 0" class="mt-2.5 flex gap-1">
          <span
            v-for="(p, i) in probeStrip"
            :key="i"
            class="nt-tip nt-tip-end h-1 flex-1 rounded-[2px]"
            :class="p.ok ? 'bg-status-running opacity-85' : 'bg-status-warning'"
            :data-tip="probeTitle(p)"
          />
        </div>
        <div class="mt-1.5 text-[11px] text-ink-muted">
          {{ t("detail.railProbeWindow") }}
          <template v-if="probeFailCount > 0">
            · {{ t("detail.railProbeFails", { n: probeFailCount }) }}
          </template>
        </div>
      </template>
      <p v-else-if="url && !running" class="text-[12.5px] text-ink-muted">{{ t("detail.railIdle") }}</p>
      <p v-else class="text-[12.5px] text-ink-muted">{{ t("detail.railProbeNoUrl") }}</p>
    </section>

    <!-- ② 资源 · 进程树 -->
    <section class="rounded-[12px] border-[0.5px] border-hairline bg-panel-bg px-4 py-3">
      <div class="mb-2 flex items-center gap-1.5">
        <h3 class="text-[12px] font-semibold text-ink-muted">{{ t("detail.railResource") }}</h3>
        <InfoTip :text="resourceTip" end />
      </div>
      <template v-if="running">
        <!-- 2×2 网格：CPU/内存各占一列，峰值/增量作次行——410px 栏内一行塞
             六段内容必然挤压折行（2026-09-21 截图实测），且溢出会把 rail 撑宽、
             连带详情页出现横向滚动 -->
        <!-- stat 块：标签行（含峰值/增量注记）在上、大数值在下——次行悬空
             的排版在两列不等高时显得突兀（2026-09-21 截图实测） -->
        <div class="grid grid-cols-2 gap-x-4">
          <div class="min-w-0">
            <div class="flex items-baseline gap-1.5 whitespace-nowrap text-[11px] text-ink-muted">
              <span>{{ t("detail.railCpu") }}</span>
              <span v-if="peakCpu !== null">
                · {{ t("detail.railPeak") }} <span class="font-mono">{{ peakCpu.toFixed(1) }}%</span>
              </span>
            </div>
            <div class="whitespace-nowrap font-mono text-[14px] font-semibold text-ink">
              {{ latestSample ? latestSample.cpu_percent.toFixed(1) : "0.0" }}<small class="text-[10.5px] font-normal text-ink-muted">%</small>
            </div>
          </div>
          <div class="min-w-0">
            <div class="flex items-baseline gap-1.5 whitespace-nowrap text-[11px] text-ink-muted">
              <span>{{ t("detail.railMem") }}</span>
              <span v-if="memDelta" class="font-mono">{{ memDelta }}</span>
            </div>
            <div class="whitespace-nowrap font-mono text-[14px] font-semibold text-ink">
              {{ latestSample ? formatMem(latestSample.mem_bytes) : t("detail.railIdle") }}
            </div>
          </div>
        </div>
        <!-- 强度条带：连续灰轨道读作“空仪表”，忙的采样以亮柱浮在其上；
             一格一采样（3s），悬停看时刻与占用 -->
        <div
          v-if="cpuStrip.length > 0"
          class="relative mt-2.5 h-1 rounded-[2px] bg-fill"
          role="img"
          :aria-label="resourceTip"
        >
          <div class="absolute inset-0 flex gap-px">
            <span
              v-for="(col, i) in cpuStrip"
              :key="i"
              class="nt-tip nt-tip-end h-full min-w-0 flex-1 rounded-[1px]"
              :class="col.cls"
              :data-tip="cpuColumnTitle(col)"
            />
          </div>
        </div>
        <div v-if="procRows.length > 0" class="mt-2.5 font-mono text-[12px]">
          <div
            v-for="row in procRows"
            :key="row.pid"
            class="nt-tip nt-tip-end flex items-center gap-2.5 py-[4.5px]"
            :style="{ paddingLeft: `${row.depth * 14}px` }"
            :data-tip="`${row.name} · pid ${row.pid} · ${row.cpu_percent.toFixed(1)}% · ${formatMem(row.mem_bytes)}`"
          >
            <span class="truncate text-ink">{{ row.name }}</span>
            <span class="flex-1" />
            <span class="w-[50px] shrink-0 text-right text-ink-secondary">
              {{ row.cpu_percent.toFixed(1) }}%
            </span>
            <span class="w-[54px] shrink-0 text-right text-ink-secondary">
              {{ formatMem(row.mem_bytes) }}
            </span>
          </div>
        </div>
      </template>
      <p v-else class="text-[12.5px] text-ink-muted">{{ t("detail.railIdle") }}</p>
    </section>

    <!-- ③ 动态 -->
    <section class="rounded-[12px] border-[0.5px] border-hairline bg-panel-bg px-4 py-3">
      <div class="mb-1.5 flex items-center gap-1.5">
        <h3 class="text-[12px] font-semibold text-ink-muted">{{ t("detail.railEvents") }}</h3>
        <InfoTip :text="t('detail.railEventsHint')" end />
      </div>
      <!-- 展开态高度封顶：全部事件在自己的容器内滚动，面板不随事件数无限生长 -->
      <div
        v-if="shownEvents.length > 0"
        :class="eventsExpanded ? 'max-h-[176px] overflow-y-auto pr-1' : ''"
      >
        <div v-for="(ev, i) in shownEvents" :key="`${ev.ts_ms}-${i}`" class="flex items-baseline gap-2 py-1">
          <span class="w-[56px] shrink-0 font-mono text-[11px] text-ink-muted">
            {{ eventTime(ev.ts_ms) }}
          </span>
          <span
            class="shrink-0 rounded-[4px] bg-fill px-1.5 py-px text-[10.5px] font-medium leading-4"
            :class="ev.actor === 'system' ? 'text-ink-muted' : 'text-ink-secondary'"
          >
            {{ actorLabel(ev.actor) }}
          </span>
          <span class="min-w-0 text-[12px] text-ink">
            {{ actionLabel(ev) }}
            <span v-if="ev.detail" class="text-ink-muted">{{ ev.detail }}</span>
          </span>
        </div>
        <button
          v-if="hiddenEventCount > 0 || eventsExpanded"
          type="button"
          class="mt-1 w-full border-t-[0.5px] border-hairline pt-1.5 text-left text-[11.5px] text-accent"
          @click="eventsExpanded = !eventsExpanded"
        >
          {{
            eventsExpanded
              ? t("detail.railEventsLess")
              : t("detail.railEventsMore", { n: hiddenEventCount })
          }}
        </button>
      </div>
      <p v-else class="text-[12.5px] text-ink-muted">{{ t("detail.railIdle") }}</p>
    </section>
  </div>
</template>
