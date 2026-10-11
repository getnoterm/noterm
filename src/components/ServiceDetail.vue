<script setup lang="ts">
import {
  Check,
  ChevronDown,
  Copy,
  Eye,
  EyeOff,
  Globe,
  Loader2,
  Play,
  RotateCw,
  Search,
  Square,
} from "@lucide/vue"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue"
import CopyValue from "@/components/CopyValue.vue"
import DetailAccessCard from "@/components/DetailAccessCard.vue"
import DetailActivityCard from "@/components/DetailActivityCard.vue"
import DetailResourcesCard from "@/components/DetailResourcesCard.vue"
import SegGroup from "@/components/SegGroup.vue"
import StatusBadge from "@/components/StatusBadge.vue"
import { cliSourceMeta } from "@/lib/cliSources"
import { api } from "@/lib/commands"
import { failReasonText, t, tError } from "@/lib/i18n"
import { openExternal } from "@/lib/opener"
import { stackBg, stackColor } from "@/lib/stacks"
import type { LiveDetail, ServiceSnapshot } from "@/lib/types"
import { useNow } from "@/lib/useNow"
import { formatDateTime, formatUptime, portOfUrl, tildePath } from "@/lib/utils"
import { useCliToolsStore } from "@/stores/clitools"
import { useLogsStore } from "@/stores/logs"
import { useToastsStore } from "@/stores/toasts"

const props = defineProps<{
  snapshot: ServiceSnapshot
  /** 当前页签（受控：状态归 App，TitleBar 的页签条与之联动） */
  tab: "info" | "logs"
}>()

const logs = useLogsStore()
const toasts = useToastsStore()

// ---------- 本地工具（Tools×Projects 依赖索引的项目侧视图） ----------
const clitools = useCliToolsStore()
const localTools = computed(() => clitools.localToolsOf(props.snapshot.config.id))

const emit = defineEmits<{
  "update:tab": [tab: "info" | "logs"]
  /** 页头动作行（v6 动作归位）：启停/重启交 App 统一执行与失败归因 */
  start: []
  stop: []
  restart: []
  /** 打开编辑弹窗（Configuration 头部「编辑」与环境变量空态链接） */
  edit: []
  /** 跨域跳转（Tools×Projects 依赖索引）：行点击 → App 编排切域直达 */
  "open-tool": [toolKey: string]
}>()
const activeTab = computed({
  get: () => props.tab,
  set: (v) => emit("update:tab", v),
})

// ---------- 实时数据单点轮询（原 DetailLiveRail 管线上移） ----------
// 历史归引擎环所有，挂载即回填完整曲线（无热身平线），3s 轮询同一命令；
// 页签切换不销毁（info/logs 共用一份），切项目即重置
const live = ref<LiveDetail | null>(null)
let liveTimer: ReturnType<typeof setInterval> | null = null

async function refreshLive() {
  try {
    live.value = await api.liveDetail(props.snapshot.config.id)
  } catch {
    /* 项目刚被删除等瞬态：下一轮轮询自愈，面板保持旧值不闪 */
  }
}

onMounted(() => {
  void refreshLive()
  liveTimer = setInterval(() => void refreshLive(), 3000)
})

onBeforeUnmount(() => {
  if (liveTimer) clearInterval(liveTimer)
})

watch(
  () => props.snapshot.config.id,
  () => {
    live.value = null
    void refreshLive()
  },
)

// ---------- 详情页的日志（复用全局流按项目过滤） ----------
const recentLogs = computed(() =>
  logs.entries.filter((l) => l.project === props.snapshot.config.id).slice(-200),
)

const logQuery = ref("")
const logFilter = ref<"all" | "out" | "err">("all")

watch(
  () => props.snapshot.config.id,
  () => {
    logQuery.value = ""
    logFilter.value = "all"
    stickBottom = true
    followPaused.value = false
  },
)

const matchedLogs = computed(() => {
  const q = logQuery.value.trim().toLowerCase()
  return recentLogs.value.filter((l) => {
    if (logFilter.value === "out" && l.stream !== "out") return false
    if (logFilter.value === "err" && !(l.stream === "err" || l.level === "error")) return false
    return !q || l.msg.toLowerCase().includes(q)
  })
})

const logBody = ref<HTMLElement | null>(null)
const followPaused = ref(false)
let stickBottom = true

function onLogScroll() {
  const el = logBody.value
  if (!el) return
  stickBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 16
  followPaused.value = !stickBottom
}

function backToBottom() {
  const el = logBody.value
  if (el) el.scrollTop = el.scrollHeight
  stickBottom = true
  followPaused.value = false
}

watch(
  () => matchedLogs.value.length,
  async () => {
    if (!stickBottom) return
    await new Promise((r) => requestAnimationFrame(r))
    const el = logBody.value
    if (el) el.scrollTop = el.scrollHeight
  },
)

const logSearchInput = ref<HTMLInputElement | null>(null)

defineExpose({
  focusLogSearch: () => {
    emit("update:tab", "logs")
    nextTick(() => {
      if (logSearchInput.value) logSearchInput.value.focus()
      else requestAnimationFrame(() => logSearchInput.value?.focus())
    })
  },
})

/** 端口：与卡片同源（访问入口解析） */
const port = computed(() => portOfUrl(props.snapshot.config.url))

const now = useNow()

const uptime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  if (!startedAt || props.snapshot.state.status !== "running") return null
  return formatUptime(startedAt, now.value)
})

const startTime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  return startedAt ? formatDateTime(startedAt) : null
})

// ---------- 状态胶囊（原型：进程存活 × 端口可达 合成） ----------
// running 态合成两信号：最近探活失败 = 运行中但无响应（琥珀）；其余 running
// = 运行中（绿）。stopped/error/starting 保持原 StatusBadge（语义更细）
const status = computed(() => props.snapshot.state.status)
const running = computed(() => status.value === "running")

const unreachable = computed(() => {
  if (!running.value) return false
  const probes = live.value?.probes ?? []
  const last = probes[probes.length - 1]
  return last != null && !last.ok
})

/** 动作主按钮（原型：唯一主按钮随状态切换）：可访问→打开；无响应→重启；
 *  停止/异常→启动；No UI 运行态无主按钮（「打开」语义整档缺席）。
 *  页签（Info/Logs）随本轮迁 TitleBar，页头只留对象级动作 */
const primaryAction = computed<"open" | "restart" | "start" | null>(() => {
  if (running.value) {
    if (unreachable.value) return "restart"
    return openable.value ? "open" : null
  }
  return "start"
})

/** 有「打开」语义：配置了访问入口且非 No UI（open_with 第三档整档缺席） */
const openable = computed(() => !!props.snapshot.config.url && !props.snapshot.config.no_ui)

/** URL 行的「打开」：系统浏览器打开访问入口，失败反馈走项目日志 */
async function openUrl() {
  const url = props.snapshot.config.url
  if (!url) return
  try {
    await openExternal(url)
  } catch (e) {
    logs.push(props.snapshot.config.id, "error", t("detail.logOpenUrlFailed", { error: String(e) }))
  }
}

// ---------- 错误块（Runtime 卡内） ----------
const errorHuman = computed(() => failReasonText(props.snapshot.state, { withDetail: false }))
const errorTech = computed(() => {
  const s = props.snapshot.state
  if (s.exit_code != null && s.exit_code !== 0) return `exit ${s.exit_code}`
  return s.message && s.fail_reason ? s.message : null
})
const errorCopyText = computed(() => [errorHuman.value, errorTech.value].filter(Boolean).join("\n"))

// ---------- Configuration 卡行内编辑（点击即编辑：hover 凹陷预告、聚焦浮白；
// Enter/失焦保存，Esc 还原。落库走 update_project，projects-changed 事件回流） ----------
const config = computed(() => props.snapshot.config)
const editingField = ref<null | "command" | "note">(null)
const editDraft = ref("")
const savingField = ref<null | "command" | "note">(null)

function startEdit(field: "command" | "note") {
  if (savingField.value) return
  editDraft.value = (field === "command" ? config.value.command : config.value.note) ?? ""
  editingField.value = field
}

function cancelEdit() {
  editingField.value = null
}

async function saveEdit() {
  const field = editingField.value
  if (!field) return
  const original = (field === "command" ? config.value.command : config.value.note) ?? ""
  const value = editDraft.value.trim()
  editingField.value = null
  if (value === original) return
  await patchConfig({ [field]: value || undefined })
}

/** 配置补丁：全量配置 + 局部字段（update_project 全量替换语义）；错误 toast */
async function patchConfig(
  patch: Partial<Pick<typeof config.value, "command" | "note" | "restart">>,
) {
  try {
    await api.updateProject({ ...config.value, ...patch, id: config.value.id })
  } catch (e) {
    toasts.push(tError(e), "error")
  }
}

const restartModel = computed({
  get: () => config.value.restart ?? "never",
  set: (v) => void patchConfig({ restart: v as "never" | "on_failure" | "always" }),
})

// ---------- 环境变量（打码展示 + 眼睛揭示；复杂编辑走编辑弹窗） ----------
const envMasked = ref(true)
const envEntries = computed(() => Object.entries(config.value.env))

/** 复制最近输出整段（带时间戳），供贴给 Agent / 同事排查 */
const logCopied = ref(false)
let logCopiedTimer: ReturnType<typeof setTimeout> | undefined

async function copyLogBundle() {
  const text = recentLogs.value.map((l) => `${l.time} ${l.msg}`).join("\n")
  try {
    await writeText(text)
  } catch (e) {
    logs.push(props.snapshot.config.id, "error", t("common.copyFailed", { error: String(e) }))
    return
  }
  logCopied.value = true
  clearTimeout(logCopiedTimer)
  logCopiedTimer = setTimeout(() => (logCopied.value = false), 1500)
}

/** 路径中段截断（列表/卡片同款 ~ 缩写）：前段省略号吃掉、末段项目名完整
 *  可读——阅读重心在"这是哪个项目"，不在中间目录层级 */
const pathParts = computed(() => {
  const full = tildePath(props.snapshot.config.path)
  const last = full.lastIndexOf("/")
  if (last <= 0) return { head: "", tail: full }
  return { head: full.slice(0, last + 1), tail: full.slice(last + 1) }
})

// ---------- 行内编辑值的复制按钮（点击值=编辑，复制走显式小按钮） ----------
const copiedField = ref<null | "command" | "note">(null)
let copiedFieldTimer: ReturnType<typeof setTimeout> | undefined

async function copyField(field: "command" | "note") {
  const text = (field === "command" ? config.value.command : config.value.note) ?? ""
  if (!text) return
  try {
    await writeText(text)
  } catch {
    return
  }
  copiedField.value = field
  clearTimeout(copiedFieldTimer)
  copiedFieldTimer = setTimeout(() => (copiedField.value = null), 1500)
}
</script>

<template>
  <div class="vt-project-card flex h-full min-h-0 w-full flex-col bg-card-bg">
    <!-- 详情页头：左列身份（名称 + 合成状态胶囊 + 访问入口主链接行），
         右上动作组（页签 + 状态驱动的主按钮 + 中性次按钮）。
         动作行在形变切换路径上——落位瞬时；主按钮随状态切换（原型裁定） -->
    <div class="shrink-0 px-6 pt-4 pb-3 lg:px-8">
      <div class="flex items-start justify-between gap-6">
        <div class="min-w-0">
          <div class="flex min-w-0 items-center gap-3">
            <div
              data-parity="detail-title"
              class="truncate text-[20px] leading-tight font-bold tracking-tight text-ink"
              :title="snapshot.config.name"
            >
              {{ snapshot.config.name }}
            </div>
            <!-- running 态合成「进程 × 可达」双信号胶囊；其余状态徽章语义更细 -->
            <span
              v-if="running"
              class="inline-flex shrink-0 items-center gap-1.5 rounded-full px-2.5 py-[3px] text-[12px] font-medium"
              :class="
                unreachable
                  ? 'bg-status-warning/10 text-status-warning-deep'
                  : 'bg-status-running/12 text-status-running-deep'
              "
            >
              <span
                class="h-[6px] w-[6px] rounded-full bg-current"
                aria-hidden="true"
              />
              {{ unreachable ? t("detail.pillUnreachable") : t("detail.pillHealthy") }}
            </span>
            <StatusBadge v-else :status="status" />
            <span
              v-if="status === 'error' && snapshot.state.started_at_ms"
              class="shrink-0 text-[12px] text-ink-muted"
            >
              {{ t("detail.lastAttempt", { time: formatDateTime(snapshot.state.started_at_ms) }) }}
            </span>
          </div>
          <!-- 访问入口升为主链接（原型）：标题正下方，可点开、可复制；
               No UI（无界面服务）整档不出 -->
          <div
            v-if="openable"
            class="mt-1 flex items-center gap-1.5 font-mono text-[12px]"
          >
            <button
              type="button"
              class="min-w-0 max-w-[420px] truncate border-b-[0.5px] border-transparent text-ink transition-colors hover:border-ink-muted disabled:pointer-events-none disabled:opacity-40"
              :title="t('detail.tipOpenUrl')"
              :disabled="status !== 'running'"
              @click="openUrl"
            >
              {{ snapshot.config.url }}
            </button>
            <CopyValue
              :text="snapshot.config.url ?? ''"
              :project-id="snapshot.config.id"
              class="shrink-0 text-ink-muted"
            />
          </div>
        </div>
        <div
          data-parity="detail-actions"
          class="flex shrink-0 flex-wrap items-center justify-end gap-2 pt-px"
        >
          <!-- 主按钮随状态切换（2026-10-11 裁定）：可访问→打开；无响应→重启；
               停止/异常→启动；No UI 运行态无主按钮 -->
          <button
            v-if="primaryAction === 'open'"
            type="button"
            class="btn-primary"
            @click="openUrl"
          >
            <Globe class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("ctx.openUrl") }}
          </button>
          <button
            v-else-if="primaryAction === 'restart'"
            type="button"
            class="btn-primary"
            @click="emit('restart')"
          >
            <RotateCw class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("common.restart") }}
          </button>
          <button
            v-else-if="primaryAction === 'start'"
            type="button"
            class="btn-primary"
            :disabled="status === 'starting'"
            @click="emit('start')"
          >
            <Loader2 v-if="status === 'starting'" class="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            <Play v-else class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("common.start") }}
          </button>
          <!-- 中性次按钮（停止在前，与动作主次分明） -->
          <template v-if="running">
            <button type="button" class="btn-secondary" :disabled="status === 'starting'" @click="emit('stop')">
              <Square class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("common.stop") }}
            </button>
            <button
              v-if="primaryAction !== 'restart'"
              type="button"
              class="btn-secondary"
              @click="emit('restart')"
            >
              <RotateCw class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("common.restart") }}
            </button>
            <button
              v-if="openable && primaryAction !== 'open'"
              type="button"
              class="btn-secondary"
              @click="openUrl"
            >
              <Globe class="h-3.5 w-3.5" aria-hidden="true" />
              {{ t("ctx.openUrl") }}
            </button>
          </template>
          <button
            v-if="!running && openable"
            type="button"
            class="btn-secondary opacity-35"
            disabled
          >
            <Globe class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("ctx.openUrl") }}
          </button>
        </div>
      </div>
    </div>

    <!-- 信息页签：两栏卡片（detail-optimization 原型；Activity 按用户裁定
         归左栏收尾，不做原型通栏）——左：运行事实 + 配置 + 动态；右：访问
         体检 + 资源。窄内容区自动换行堆叠 -->
    <div
      v-if="activeTab === 'info'"
      data-parity="detail-scroll"
      class="min-h-0 flex-1 overflow-x-hidden overflow-y-auto px-6 pb-8 lg:px-8"
    >
      <div class="flex flex-wrap items-start gap-5">
        <!-- 左栏：运行事实 → 配置 → 动态 → 本地工具 -->
        <div class="flex min-w-[320px] flex-1 flex-col gap-4">
          <section class="dcard">
            <h3 class="mb-1 text-[12.5px] font-semibold text-ink">{{ t("detail.runtime") }}</h3>
            <!-- 错误块：本地化归因 + 技术细节各一行，点击复制 -->
            <div v-if="errorHuman" class="border-t-[0.5px] border-hairline py-2.5 first:border-t-0">
              <CopyValue
                :text="errorCopyText"
                :project-id="snapshot.config.id"
                class="block w-fit min-w-0"
              >
                <span class="block text-[12.5px] font-medium text-status-error-deep">
                  {{ errorHuman }}
                </span>
                <span v-if="errorTech" class="block font-mono text-[11.5px] text-status-error-deep">
                  {{ errorTech }}
                </span>
              </CopyValue>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.port") }}</span>
              <div class="min-w-0 font-mono text-[12px]">
                <CopyValue
                  v-if="port"
                  :text="port"
                  :project-id="snapshot.config.id"
                  class="w-fit text-ink"
                >
                  {{ port }}
                </CopyValue>
                <span v-else class="text-ink-muted">—</span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.pid") }}</span>
              <div class="min-w-0 font-mono text-[12px]">
                <CopyValue
                  v-if="snapshot.state.pid"
                  :text="String(snapshot.state.pid)"
                  :project-id="snapshot.config.id"
                  class="w-fit text-ink"
                >
                  {{ snapshot.state.pid }}
                </CopyValue>
                <span v-else class="text-ink-muted">—</span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.startedAt") }}</span>
              <span class="min-w-0 font-mono text-[12px] text-ink">{{ startTime ?? "—" }}</span>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.uptime") }}</span>
              <span class="min-w-0 font-mono text-[12px] text-ink">{{ uptime ?? "—" }}</span>
            </div>
          </section>

          <section class="dcard">
            <div class="mb-1 flex items-center justify-between">
              <h3 class="text-[12.5px] font-semibold text-ink">{{ t("detail.configuration") }}</h3>
              <!-- 编辑入口右对齐在卡头行（2026-10-11 裁定）：复杂编辑（路径/
                   环境变量等）进弹窗；TitleBar ⋯ 菜单另有同名入口 -->
              <button
                type="button"
                class="text-[12px] font-medium text-ink-muted transition-colors hover:text-ink"
                :title="t('detail.openEditHint')"
                @click="emit('edit')"
              >
                {{ t("detail.editConfig") }}
              </button>
            </div>
            <!-- 值行交互语言（可编辑/直接复制两类统一，2026-10-11 定稿）：
                 hover 药丸同款（rounded-6 + bg-fill-hover + 负边距内收，静止
                 文本与普通值行左缘对齐）；尾部复制符号同款（h-3.5、hover 淡入、
                 垂直居中）。差异只在语义：可编辑值=药丸是编辑入口（点击原位
                 变身输入框，药丸几何=输入框几何），复制是药丸右侧的显式按钮
                 （全显、自身 hover 变深）；直接复制值=整个药丸一个目标，
                 尾部符号 60% 弱化作点击后果提示（CopyValue） -->
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.command") }}</span>
              <div class="min-w-0">
                <input
                  v-if="editingField === 'command'"
                  v-model="editDraft"
                  type="text"
                  class="-mx-1.5 w-[calc(100%+12px)] rounded-[6px] border-[0.5px] border-hairline-strong bg-field-focus px-1.5 py-0.5 font-mono text-[12px] text-ink outline-none"
                  spellcheck="false"
                  @keydown.enter.prevent="saveEdit"
                  @keydown.esc="cancelEdit"
                  @blur="saveEdit"
                />
                <div v-else class="group flex min-w-0 cursor-pointer items-center gap-1">
                  <span
                    class="-mx-1.5 min-w-0 flex-1 truncate rounded-[6px] border-[0.5px] border-transparent px-1.5 py-0.5 font-mono text-[12px] text-ink transition-colors hover:bg-fill-hover"
                    :title="t('detail.clickToEdit')"
                    @click="startEdit('command')"
                  >
                    {{ snapshot.config.command }}
                  </span>
                  <button
                    type="button"
                    class="focus-ring shrink-0 cursor-pointer rounded-[5px] text-ink-muted opacity-0 transition-[opacity,color] group-hover:opacity-100 hover:text-ink focus-visible:opacity-100"
                    :title="t('detail.clickCopy')"
                    :aria-label="t('detail.clickCopy')"
                    @click="copyField('command')"
                  >
                    <Check v-if="copiedField === 'command'" class="h-3.5 w-3.5 text-status-running" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.path") }}</span>
              <!-- 中段截断单行（2026-10-11 裁定，与列表/卡片的 ~ 缩写同一心智）：
                   前段目录省略号、末段项目名完整；title 兜底全路径 -->
              <div class="min-w-0 font-mono text-[12px]">
                <!-- CopyValue 自身作约束容器（flex + max-w-full）：内嵌 w-fit
                     inline 容器拿不到宽度约束，截断永远不生效（真机实录） -->
                <CopyValue
                  :text="snapshot.config.path"
                  :project-id="snapshot.config.id"
                  class="flex max-w-full min-w-0 items-center text-ink"
                >
                  <span class="flex min-w-0 items-baseline" :title="snapshot.config.path">
                    <span class="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">{{ pathParts.head }}</span>
                    <span class="shrink-0 whitespace-nowrap">{{ pathParts.tail }}</span>
                  </span>
                </CopyValue>
              </div>
            </div>
            <!-- 自动重启：枚举字段用原生下拉（原型裁定：选项不是文本） -->
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("dialog.restartLabel") }}</span>
              <div class="relative w-fit">
                <select
                  v-model="restartModel"
                  class="cursor-pointer appearance-none rounded-[6px] border border-transparent bg-fill py-0.5 pr-5 pl-1.5 text-[12px] text-ink transition-colors hover:border-hairline focus:border-hairline-strong focus:bg-field-focus focus:outline-none"
                  :aria-label="t('dialog.restartLabel')"
                >
                  <option value="never">{{ t("dialog.restartNever") }}</option>
                  <option value="on_failure">{{ t("dialog.restartOnFailure") }}</option>
                  <option value="always">{{ t("dialog.restartAlways") }}</option>
                </select>
                <ChevronDown
                  class="pointer-events-none absolute top-1/2 right-1.5 h-3 w-3 -translate-y-1/2 text-ink-muted"
                  aria-hidden="true"
                />
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("dialog.noteLabel") }}</span>
              <div class="min-w-0">
                <input
                  v-if="editingField === 'note'"
                  v-model="editDraft"
                  type="text"
                  class="-mx-1.5 w-[calc(100%+12px)] rounded-[6px] border-[0.5px] border-hairline-strong bg-field-focus px-1.5 py-0.5 text-[12px] text-ink outline-none"
                  spellcheck="false"
                  @keydown.enter.prevent="saveEdit"
                  @keydown.esc="cancelEdit"
                  @blur="saveEdit"
                />
                <div v-else class="group flex min-w-0 cursor-pointer items-center gap-1">
                  <span
                    class="-mx-1.5 min-w-0 flex-1 truncate rounded-[6px] border-[0.5px] border-transparent px-1.5 py-0.5 text-[12px] transition-colors hover:bg-fill-hover"
                    :class="snapshot.config.note ? 'text-ink' : 'text-ink-muted'"
                    :title="t('detail.clickToEdit')"
                    @click="startEdit('note')"
                  >
                    {{ snapshot.config.note || t("detail.noNote") }}
                  </span>
                  <button
                    v-if="snapshot.config.note"
                    type="button"
                    class="focus-ring shrink-0 cursor-pointer rounded-[5px] text-ink-muted opacity-0 transition-[opacity,color] group-hover:opacity-100 hover:text-ink focus-visible:opacity-100"
                    :title="t('detail.clickCopy')"
                    :aria-label="t('detail.clickCopy')"
                    @click="copyField('note')"
                  >
                    <Check v-if="copiedField === 'note'" class="h-3.5 w-3.5 text-status-running" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.stacksLabel") }}</span>
              <div class="flex min-w-0 flex-wrap items-center gap-1.5">
                <span
                  v-for="stack in snapshot.config.stacks"
                  :key="`stack-${stack.name}`"
                  class="rounded-[6px] px-1.5 py-0.5 text-[11px] font-medium leading-[16px]"
                  :style="{ color: stackColor(stack.name), backgroundColor: stackBg(stackColor(stack.name)) }"
                >
                  {{ stack.name }}<template v-if="stack.version"> · {{ stack.version }}</template>
                </span>
                <span
                  v-for="tag in snapshot.config.tags"
                  :key="`tag-${tag}`"
                  class="rounded-full bg-fill px-[9px] py-px text-[12px] leading-[18px] text-ink-secondary"
                >
                  {{ tag }}
                </span>
                <span
                  v-if="!snapshot.config.stacks?.length && !snapshot.config.tags?.length"
                  class="text-[12px] text-ink-muted"
                >
                  —
                </span>
              </div>
            </div>
            <div class="drow">
              <span class="text-[12px] text-ink-secondary">{{ t("detail.tabEnv") }}</span>
              <div class="min-w-0">
                <div v-if="envEntries.length === 0" class="flex items-center gap-2">
                  <span class="text-[12px] text-ink-muted">{{ t("detail.emptyEnv") }}</span>
                  <button
                    type="button"
                    class="text-[12px] font-medium text-ink-muted transition-colors hover:text-ink"
                    @click="emit('edit')"
                  >
                    {{ t("dialog.addVariable") }}
                  </button>
                </div>
                <div v-else class="flex items-center gap-2">
                  <span class="font-mono text-[12px] text-ink">
                    {{ t("detail.envCount", { n: envEntries.length }) }}
                  </span>
                  <button
                    type="button"
                    class="shrink-0 text-ink-muted transition-colors hover:text-ink"
                    :title="envMasked ? t('detail.envShow') : t('detail.envHide')"
                    :aria-label="envMasked ? t('detail.envShow') : t('detail.envHide')"
                    @click="envMasked = !envMasked"
                  >
                    <EyeOff v-if="envMasked" class="h-3.5 w-3.5" />
                    <Eye v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
                <div v-if="envEntries.length > 0 && !envMasked" class="mt-1 space-y-0.5">
                  <div
                    v-for="[key, value] in envEntries"
                    :key="key"
                    class="grid grid-cols-[130px_1fr] items-baseline gap-3"
                  >
                    <span class="break-all font-mono text-[11.5px] font-semibold text-ink">{{ key }}</span>
                    <span class="break-all font-mono text-[11.5px] text-ink-secondary">{{ value }}</span>
                  </div>
                </div>
              </div>
            </div>
          </section>

          <!-- 动态（原型通栏 → 用户裁定归左栏收尾：阅读重心在事实与配置） -->
          <DetailActivityCard :events="live?.events ?? []" />

          <!-- 本地工具（Tools×Projects 依赖索引）：有命中才渲染 -->
          <div v-if="localTools.length > 0" class="dcard">
            <h3 class="mb-1 text-[12.5px] font-semibold text-ink">{{ t("detail.localTools") }}</h3>
            <button
              v-for="[toolKey, toolName] in localTools"
              :key="toolKey"
              type="button"
              class="focus-ring flex w-full min-w-0 cursor-pointer items-baseline gap-3 border-t-[0.5px] border-hairline py-2 text-left transition-colors first:border-t-0 first:pt-1 hover:bg-fill-hover"
              :title="t('detail.localToolsJump', { name: toolName })"
              @click="emit('open-tool', toolKey)"
            >
              <span class="min-w-0 flex-1 truncate font-mono text-[12.5px] font-semibold text-ink">{{ toolName }}</span>
              <span class="shrink-0 text-[11px] text-ink-muted">
                {{ t(cliSourceMeta(clitools.tools.find((e) => e.tool.key === toolKey)?.tool.source ?? "unknown").label) }}
              </span>
            </button>
          </div>
        </div>

        <!-- 右栏：访问体检 + 资源（数据由本组件单点轮询注入） -->
        <div class="flex w-[clamp(280px,32%,360px)] shrink-0 flex-col gap-4">
          <DetailAccessCard :snapshot="snapshot" :live="live" />
          <DetailResourcesCard :snapshot="snapshot" :live="live" />
        </div>
      </div>
    </div>

    <!-- 日志页签：全高主体 + 搜索/过滤 + 自动跟随 -->
    <div v-else class="relative flex min-h-0 flex-1 flex-col px-6 pb-6 lg:px-8">
      <div class="flex shrink-0 items-center gap-2.5">
        <div
          class="flex h-[28px] w-[200px] items-center gap-1.5 rounded-[6px] border-[0.5px] border-hairline bg-fill px-2.5 transition-colors focus-within:border-hairline-strong focus-within:bg-card-bg"
        >
          <Search class="h-3 w-3 shrink-0 text-ink-muted" />
          <input
            ref="logSearchInput"
            v-model="logQuery"
            type="text"
            :placeholder="t('detail.searchLogs')"
            :aria-label="t('detail.searchLogs')"
            class="w-full border-none bg-transparent text-[12.5px] leading-none text-ink outline-none placeholder:text-ink-muted"
            @keydown.esc="logQuery = ''"
          />
        </div>
        <SegGroup
          v-model="logFilter"
          class="w-[168px]"
          fill
          :options="[
            { value: 'all', label: t('logs.all') },
            { value: 'out', label: t('logs.out') },
            { value: 'err', label: t('logs.err') },
          ]"
        />
        <span class="text-[11px] text-ink-muted" :title="t('detail.truncatedHint')">
          {{ t("detail.recentCount", { n: recentLogs.length }) }}
          <template v-if="logQuery">
            · {{ t("detail.matchCount", { n: matchedLogs.length }) }}
          </template>
        </span>
      </div>
      <div class="relative mt-3 flex min-h-0 flex-1">
        <div
          ref="logBody"
          role="log"
          :aria-label="t('detail.recentLogs')"
          class="log-selectable min-h-0 w-full overflow-y-auto rounded-[8px] bg-fill p-4 font-mono text-[11px] leading-relaxed select-text cursor-text"
          @scroll="onLogScroll"
        >
          <div v-for="(log, i) in matchedLogs" :key="i" class="py-[2px] pl-[63px] [text-indent:-63px]">
            <span class="mr-[10px] text-ink-muted">{{ log.time }}</span>
            <span
              class="break-words"
              :class="log.level === 'error' ? 'text-status-error-deep' : 'text-ink-secondary'"
            >
              {{ log.msg }}
            </span>
          </div>
          <div v-if="matchedLogs.length === 0" class="py-10 text-center text-ink-muted">
            {{ logQuery ? t("detail.noLogMatch", { query: logQuery }) : t("detail.noLogs") }}
          </div>
        </div>
        <button
          type="button"
          class="absolute right-3 top-3 text-ink-muted transition-colors hover:text-ink"
          :title="t('detail.copyLogs')"
          :aria-label="t('detail.copyLogs')"
          @click="copyLogBundle"
        >
          <Check v-if="logCopied" class="h-3.5 w-3.5 text-status-running" />
          <Copy v-else class="h-3.5 w-3.5" />
        </button>
      </div>

      <Transition name="fade-y">
        <button
          v-if="followPaused"
          type="button"
          class="absolute inset-x-0 bottom-10 mx-auto flex h-9 w-9 cursor-pointer items-center justify-center rounded-full border-[0.5px] border-hairline bg-card-bg text-ink-secondary shadow-[var(--nt-shadow-float)] transition-colors hover:text-ink"
          :title="t('logs.toBottom')"
          :aria-label="t('logs.toBottom')"
          @click="backToBottom"
        >
          <ChevronDown class="h-4 w-4" />
        </button>
      </Transition>
    </div>
  </div>
</template>
