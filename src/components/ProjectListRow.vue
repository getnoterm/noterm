<script setup lang="ts">
import { ExternalLink, Loader2, Play, Square } from "@lucide/vue"
import { computed, ref } from "vue"
import { failReasonText, statusLabel, t } from "@/lib/i18n"
import { openExternal } from "@/lib/opener"
import type { ServiceSnapshot } from "@/lib/types"
import { useNow } from "@/lib/useNow"
import { formatUptime, portOfUrl, shortPath } from "@/lib/utils"
import { useLogsStore } from "@/stores/logs"
import { serviceActions } from "@/stores/projects"

const props = defineProps<{
  snapshot: ServiceSnapshot
  /** View Transitions 锚点标记（被点击的行，与卡片共用 active-project-card 图层） */
  transitioning?: boolean
  /** 多选选中态（Cmd/Shift 点击由 App 维护） */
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

/** 点击语义：Cmd/Ctrl 加减选中，Shift 范围选中，普通点击进详情 */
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

/** 状态点颜色（人话状态的微缩形态：色即状态，不占文字位） */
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

/** 启停按钮的方向语义：启动中按"停止"（与卡片一致） */
const running = computed(
  () => props.snapshot.state.status === "running" || props.snapshot.state.status === "starting",
)

/** 端口：与卡片同源（手动填写的访问入口解析） */
const port = computed(() => portOfUrl(props.snapshot.config.url))

const now = useNow()

const uptime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  // 仅运行中计时长：error 态保留的是上次尝试的时刻，显示"运行 x 小时"会与"无法启动"同屏自相矛盾
  if (!startedAt || props.snapshot.state.status !== "running") return null
  return formatUptime(startedAt, now.value)
})

/** 名称列第二行：错误优先展示人话归因（红，带「启动失败：」前缀——原始报错对
 *  不懂终端的人是恐慌放大器）、可点击直落日志页签；否则备注（与名称同文时隐藏）；
 *  空时占位保持行高稳定 */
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

/** 行内操作：错误态重试走 restart 清残留 waiter，其余启停 */
async function runAction(kind: "start" | "stop" | "restart", ev?: MouseEvent) {
  if (busy.value) return // 主动交还焦点：点击残留的焦点不能把 hover 操作组钉在屏上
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
  <!-- 铁律（vt.ts 编排契约）：本行在卡片↔详情切换路径上——锚点类由 App 挂
       （transitioning），行内不携带任何进入/退出过渡；hover 底色用瞬时
       background 切换而非 transition-colors，避免形变期间出现第二动画时钟。
       行为备忘录式圆角内嵌块：无行间分隔线，hover/选中 = 圆角填充。 -->
  <div
    class="list-grid group relative mx-3 my-[2px] cursor-pointer rounded-[8px] py-[10px] pl-3 pr-4 hover:bg-fill-active"
    :class="[
      snapshot.state.status === 'error' ? 'bg-status-error/[0.06]' : '',
      transitioning ? 'vt-project-card' : '',
      selected ? 'row-selected' : '',
    ]"
    :aria-label="`${snapshot.config.name}，${statusLabel(snapshot.state.status)}`"
    @click="onClick"
    @contextmenu.prevent.stop="emit('menu', { x: $event.clientX, y: $event.clientY })"
  >
    <!-- 状态点（14px 列居中）：运行中带脉冲外环，启动中闪烁，其余静态色点 -->
    <span class="flex justify-center" aria-hidden="true">
      <span v-if="isRunning" class="relative flex h-[7px] w-[7px]">
        <span class="absolute inset-0 rounded-full bg-status-running" />
        <span class="absolute inset-0 animate-pulse-ring rounded-full bg-status-running" />
      </span>
      <span v-else class="h-[7px] w-[7px] rounded-full" :class="dotClass" />
    </span>

    <!-- 名称列：名称（+运行中/正在启动徽标）/ 下缀备注（错误时改显「启动失败：」归因，
         可点击直落日志页签） -->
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
        <!-- 错误归因：人话前缀 + 点击直落日志（最顺手自救路径） -->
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

    <!-- 路径列：独立列纵向居中（与参考稿一致），~ 缩写省横向空间，悬停看全路径 -->
    <div
      class="truncate font-mono text-[11.5px] text-ink-muted"
      :title="snapshot.config.path"
    >
      {{ shortPath(snapshot.config.path) }}
    </div>

    <!-- 端口列：右对齐定宽（无冒号自明语境）；无端口留空 -->
    <div class="text-right font-mono text-[11.5px] text-ink-secondary">
      {{ port ?? "" }}
    </div>

    <!-- 时长列：运行中绿字（deep 变体，AA 对比度）加粗，其余 "—"。
         纯文本常驻——启停/打开移入独立操作列，看信息与拿操作不再互斥 -->
    <div
      class="text-right font-mono text-[11.5px] whitespace-nowrap"
      :class="isRunning ? 'font-semibold text-status-running-deep' : 'text-ink-muted'"
    >
      {{ uptime ?? "—" }}
    </div>

    <!-- 操作列：运行中「打开」常驻（vibe coder 第一动作不藏 hover）、错误「重试」常驻；
         启停 hover 显现（pointer-events 跟随，杜绝隐形点击热区）。
         tabindex=-1：键盘经 Space 直达启停（区域模型），Tab 不进行内 -->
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
