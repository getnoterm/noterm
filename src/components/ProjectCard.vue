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
  /** View Transitions 锚点标记（被点击的卡片） */
  transitioning?: boolean
  /** 多选选中态（Cmd/Shift 点击由 App 维护） */
  selected?: boolean
}>()

const emit = defineEmits<{
  open: []
  menu: [pos: { x: number; y: number }]
  selectToggle: []
  selectRange: []
}>()

const logs = useLogsStore()

/** 错误行文案：按 fail_reason 码本地化（技术细节缀尾），无码回落原始 message */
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

/** 端口：从手动填写的访问入口解析，Phase 3 换自动检测数据源 */
const port = computed(() => portOfUrl(props.snapshot.config.url))

const now = useNow()

/** 启动展示窗口：刚进入 running 的前几秒仍呈现"启动中"（进程已起、服务未必就绪） */
const booting = computed(() => {
  if (props.snapshot.state.status !== "running") return false
  const startedAt = props.snapshot.state.started_at_ms
  return startedAt != null && now.value - startedAt < STARTING_WINDOW_MS
})

/** 运行时长：仅运行/启动中展示 */
const uptime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  // 仅运行中计时长：error 态保留的是上次尝试的时刻，显示"运行 x 小时"会与"无法启动"同屏自相矛盾
  if (!startedAt || props.snapshot.state.status !== "running") return null
  return formatUptime(startedAt, now.value)
})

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

/** 卡片级操作：免进详情页；错误态的重试走 restart 清掉残留 waiter */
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
    <!-- v5 卡片：hairline 边 + 静置无阴影，hover 只加阴影与加深边（不上浮）。
         技术栈/标签 chips 按 v5 反模式从密集网格移除（详情页与侧栏承载）。
         单击即开详情（按钮区 .stop 隔离，无冲突）；Enter/空格仅当卡片自身聚焦时开详情
        （.self 守卫：从内部按钮冒泡的按键不能被劫持，否则键盘无法启停服务）。
         等高网格单元：grid 拉伸到行高，justify-between 让按钮组永远贴底。
         模板根部不能放注释——dev 编译会保留注释节点使组件成为 fragment，
         破坏 test-utils 对根元素的事件派发 -->
    <!-- 上半：标题 + 状态（点+文字）/ 备注 / 字段 -->
    <div>
      <div class="mb-3 flex items-start justify-between gap-2">
        <div data-parity="card-title" class="truncate text-[14px] font-semibold text-ink" :title="snapshot.config.path">
          {{ snapshot.config.name }}
        </div>
        <StatusBadge dense :status="snapshot.state.status" :booting="booting" />
      </div>
      <!-- 备注：标题下的人话用途槽（可选；错误信息已移至底部按钮行） -->
      <div
        v-if="snapshot.config.note"
        class="mb-2 truncate text-[11px] leading-[16px] text-ink-muted"
        :title="snapshot.config.note"
      >
        {{ snapshot.config.note }}
      </div>

      <!-- 端口 / 路径：空值整行隐藏，不用占位符。
           运行时长移到操作行右端（原字段行会让运行中的卡片比停止态高一截） -->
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

    <!-- 下半：操作行（v5 §6 中性实心启停钮：灰底、图标随色，禁状态着色）。
         区域键盘模型：画廊容器是唯一 Tab 停靠点，卡片上的按钮 tabindex=-1
         （点击照常）——键盘路径 = 方向键选中 + Enter 进详情 -->
    <div class="flex items-center gap-2 pt-2.5">
      <template v-if="snapshot.state.status === 'starting'">
        <!-- 启动中也给停止出口：卡死在"正在启动"不必进详情；停止可逆，中性色不渲染成危险操作 -->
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
        <!-- 停止随时可逆（再点启动即可），中性色；红色只留给删除 -->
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
        <!-- 报错态：重试按钮（走 restart 清残留 waiter）+ 简短人话归因同排，
             截断保一行、悬停全文、点击进详情看日志 -->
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
      <!-- 运行时长：操作行右端（运行中才显示），与列表行同色（deep 变体） -->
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
