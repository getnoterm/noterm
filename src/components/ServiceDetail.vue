<script setup lang="ts">
import {
  Check,
  ChevronDown,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  Folder,
  Loader2,
  Play,
  RotateCw,
  Search,
  Square,
} from "@lucide/vue"
import { writeText } from "@tauri-apps/plugin-clipboard-manager"
import { computed, nextTick, ref, watch } from "vue"
import CopyValue from "@/components/CopyValue.vue"
import DetailLiveRail from "@/components/DetailLiveRail.vue"
import SegGroup from "@/components/SegGroup.vue"
import StatusBadge from "@/components/StatusBadge.vue"
import { cliSourceMeta } from "@/lib/cliSources"
import { failReasonText, t } from "@/lib/i18n"
import { openExternal } from "@/lib/opener"
import { stackBg, stackColor } from "@/lib/stacks"
import type { ServiceSnapshot } from "@/lib/types"
import { useNow } from "@/lib/useNow"
import { formatDateTime, formatUptime, portOfUrl, tildePath } from "@/lib/utils"
import { useCliToolsStore } from "@/stores/clitools"
import { useLogsStore } from "@/stores/logs"

const props = defineProps<{
  snapshot: ServiceSnapshot
  /** 当前页签（受控：状态归 App，TitleBar 的页签条与之联动） */
  tab: "info" | "logs"
}>()

const logs = useLogsStore()

// ---------- 本地工具（Tools×Projects 依赖索引的项目侧视图） ----------
// 引擎每轮扫描重算（dep_index.rs：node_modules/.bin 软链 + Cargo.toml 声明
// → 命中全局清单）；有命中才渲染区块。行点击经 App 跨域直达工具详情
const clitools = useCliToolsStore()
const localTools = computed(() => clitools.localToolsOf(props.snapshot.config.id))

// ---------- 两页签：信息（合并节，高信息密度）/ 日志（全高主体） ----------
// activeTab 受控（props.tab），App 监听 update:tab 持有状态——
// 页签条与本组件共用同一状态
const emit = defineEmits<{
  "update:tab": [tab: "info" | "logs"]
  /** 页头动作行（v6 动作归位）：启停/重启交 App 统一执行与失败归因
   *  （runDetailAction 与卡片/列表行内按钮同一口径） */
  start: []
  stop: []
  restart: []
  /** 页头动作行「在 Finder 中显示」（2026-09-29 频率归位对调：项目域路径
   *  高频进动作行；执行在 App 的 revealDetail，失败归因走项目日志） */
  reveal: []
  /** 跨域跳转（Tools×Projects 依赖索引）：「本地工具」行点击 → App 编排
   *  切工具域并直达该工具详情（瞬时落位，不引入新形变命名） */
  "open-tool": [toolKey: string]
}>()
const activeTab = computed({
  get: () => props.tab,
  set: (v) => emit("update:tab", v),
})

// 详情页的日志直接复用全局流按项目过滤（无需额外拉取管道）
const recentLogs = computed(() =>
  logs.entries.filter((l) => l.project === props.snapshot.config.id).slice(-200),
)

const logQuery = ref("")
const logFilter = ref<"all" | "out" | "err">("all")

// 切换项目：搜索词/过滤器是上一个项目的排查上下文，不能带过去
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

// 日志自动跟随：贴底时新行到达即滚到底；用户上翻则不打扰。
// 回底浮标与 LogPanel 同款语义：暂停跟随必须可见、可一键恢复——
// 否则新日志默默不再滚动，用户会误以为服务停了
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
    await nextTick()
    const el = logBody.value
    if (el) el.scrollTop = el.scrollHeight
  },
)

// ⌘F 落点：详情态搜日志（App 的全局快捷键经此聚焦），顺带切到日志页签
const logSearchInput = ref<HTMLInputElement | null>(null)

defineExpose({
  focusLogSearch: () => {
    emit("update:tab", "logs")
    // 受控页签要经父组件回传 props 才会重渲染，一次 nextTick 可能不够；
    // 双帧兜底确保聚焦目标已挂载
    nextTick(() => {
      if (logSearchInput.value) logSearchInput.value.focus()
      else requestAnimationFrame(() => logSearchInput.value?.focus())
    })
  },
})

/** 端口：与卡片同源（手动填写的访问入口解析） */
const port = computed(() => portOfUrl(props.snapshot.config.url))

const now = useNow()

const uptime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  // 仅运行中计时长：error 态保留的是上次尝试的时刻，显示"运行 x 小时"会与"无法启动"同屏自相矛盾
  if (!startedAt || props.snapshot.state.status !== "running") return null
  return formatUptime(startedAt, now.value)
})

const startTime = computed(() => {
  const startedAt = props.snapshot.state.started_at_ms
  return startedAt ? formatDateTime(startedAt) : null
})

// 错误块：人话归因（fail_reason 码本地化）+ 技术细节单独成行（exit code /
// OS 错误原文）——两者不重复；复制内容 = 界面所见全部（排查直接贴给 Agent）
const errorHuman = computed(() => failReasonText(props.snapshot.state, { withDetail: false }))
const errorTech = computed(() => {
  const s = props.snapshot.state
  if (s.exit_code != null && s.exit_code !== 0) return `exit ${s.exit_code}`
  return s.message && s.fail_reason ? s.message : null
})
const errorCopyText = computed(() => [errorHuman.value, errorTech.value].filter(Boolean).join("\n"))

// 复制走 Tauri 剪贴板插件（WKWebView 无可靠 navigator.clipboard）；
// 成功反馈由各复制点就地呈现（图标/对勾），失败才记日志或 toast

/** 复制最近输出整段（带时间戳），供贴给 Agent / 同事排查。
 *  成功后按钮短暂变对勾（1.5s），失败保持复制图标；均不弹 toast */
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

// 环境变量：默认打码（与 MCP 令牌同一保密标准），眼睛按需揭示
const envMasked = ref(true)
const envEntries = computed(() => Object.entries(props.snapshot.config.env))

const restartLabel = computed(() => {
  switch (props.snapshot.config.restart) {
    case "on_failure":
      return t("dialog.restartOnFailure")
    case "always":
      return t("dialog.restartAlways")
    default:
      return t("dialog.restartNever")
  }
})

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

// ---------- 页头动作行（v6 动作归位，2026-09-29）----------
// 启停按钮形制遵守 v5 铁律：中性灰底 + currentColor 图标，图标形状表方向，
// 禁止按运行状态着色；执行中（starting）转 spinner 并禁用
const status = computed(() => props.snapshot.state.status)
const alive = computed(() => status.value === "running" || status.value === "starting")
const running = computed(() => status.value === "running")

function runToggle() {
  if (alive.value) emit("stop")
  else emit("start")
}

/** 路径展示折行优化：斜杠后插零宽断点，长路径在段边界换行而非单词中间硬折。
 *  展示统一 ~ 缩写（复制仍为绝对路径，见 CopyValue 的 text prop） */
const breakablePath = computed(() =>
  tildePath(props.snapshot.config.path).replaceAll("/", "/\u200b"),
)
</script>

<template>
  <!-- 纯内容区：对象级高频动作在页头动作行、低频/破坏性在 TitleBar ⋯ 菜单，
       页面承载信息（vt 锚点保留 View Transition 形变）。
       v5：详情态全窗覆盖（含侧栏区域），白底直通工具栏下缘；区块靠节标题与
       hairline 组织；v6（2026-09-29）：信息表迁 fgrid 两列网格（见 style.css） -->
  <div class="vt-project-card flex h-full min-h-0 w-full flex-col bg-card-bg">
    <!-- 详情页头（v6 dheadrow）：左列身份（名称 + 状态徽章 + 紧邻语境值），
         右上动作组（页签 + 对象级高频动作，与右栏右缘对齐成"右=动作与产物"
         地带）。动作行在卡片↔详情形变切换路径上——落位瞬时，只保留 hover 的
         transition-colors；启停不按状态着色（v5 铁律） -->
    <div class="shrink-0 px-6 pt-4 pb-3 lg:px-8">
      <div class="flex items-start justify-between gap-6">
        <div class="min-w-0">
          <div class="flex min-w-0 items-center gap-3">
            <!-- 截断时 tooltip 兜底：详情态项目名是"我在哪"的最后线索 -->
            <div
              data-parity="detail-title"
              class="truncate text-[20px] leading-tight font-bold tracking-tight text-ink"
              :title="snapshot.config.name"
            >
              {{ snapshot.config.name }}
            </div>
            <StatusBadge :status="snapshot.state.status" />
            <span
              v-if="snapshot.state.status === 'error' && snapshot.state.started_at_ms"
              class="shrink-0 text-[12px] text-ink-muted"
            >
              {{ t("detail.lastAttempt", { time: formatDateTime(snapshot.state.started_at_ms) }) }}
            </span>
          </div>
        </div>
        <div
          data-parity="detail-actions"
          class="flex shrink-0 flex-wrap items-center justify-end gap-2 pt-px"
        >
          <!-- 页签（信息/日志）右置，与动作行同带（v6 前驻标题行的页签随动作
               归位迁入页头，结构不变：仍受控于 App 的 tab 状态） -->
          <SegGroup
            v-model="activeTab"
            class="shrink-0"
            tablist
            :options="[
              { value: 'info', label: t('detail.tabInfo') },
              { value: 'logs', label: t('detail.tabLogs') },
            ]"
          />
          <span class="h-4 w-px shrink-0 bg-hairline" aria-hidden="true" />
          <!-- 启动/停止：图标随状态换形（▶/■/启动中 spinner），中性色 -->
          <button
            type="button"
            class="btn-secondary"
            :disabled="status === 'starting'"
            @click="runToggle"
          >
            <Loader2 v-if="status === 'starting'" class="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            <Square v-else-if="running" class="h-3.5 w-3.5" aria-hidden="true" />
            <Play v-else class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t(alive ? "common.stop" : "common.start") }}
          </button>
          <!-- 重启：运行态才出（停止态重启 = 先启动，语义重复） -->
          <button v-if="running" type="button" class="btn-secondary" @click="emit('restart')">
            <RotateCw class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("common.restart") }}
          </button>
          <!-- 打开：有访问入口才出；未运行时禁用（同 URL 行打开钮的口径） -->
          <button
            v-if="snapshot.config.url"
            type="button"
            class="btn-secondary"
            :disabled="status !== 'running'"
            @click="openUrl"
          >
            <ExternalLink class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("ctx.openUrl") }}
          </button>
          <!-- 在 Finder 中显示（2026-09-29 频率归位对调：项目域路径是高频
               操作对象——查看/拖拽/IDE 打开都从它出发，常驻动作行；工具域
               的 Finder 低频，对称地收 ⋯ 菜单） -->
          <button type="button" class="btn-secondary" @click="emit('reveal')">
            <Folder class="h-3.5 w-3.5" aria-hidden="true" />
            {{ t("detail.tipReveal") }}
          </button>
        </div>
      </div>
    </div>

    <!-- 信息页签：双栏——左基础信息 fgrid（标签上值下两列网格 + 长值跨列收尾，
         阅读动线收在 ~700px），右「实时体检」栏（探活/资源曲线/进程树/动态，
         见 DetailLiveRail，统一 410px） -->
    <div
      v-if="activeTab === 'info'"
      data-parity="detail-scroll"
      class="min-h-0 flex-1 overflow-x-hidden overflow-y-auto px-6 pb-8 lg:px-8"
    >
      <div class="flex items-start gap-6">
        <section class="min-w-0 max-w-[700px] flex-1">
          <!-- 基础信息 fgrid（v6 迁移定稿，与工具域共用 style.css 实现）：短事实
               两列成对（端口|PID / 启动时间|运行时长 / 重启策略|备注），长值
               （访问入口/启动命令/项目路径）.wide 跨列收尾；状态在页头徽章已说，
               表内不重复 -->
          <div data-parity="detail-fgrid" class="fgrid">
            <!-- 错误整块（wide 收头）：本地化归因 + 技术细节（exit code /
                 OS 错误原文）各一行，点击复制（排查时直接贴给 Agent / 同事） -->
            <div v-if="errorHuman" class="fcell wide">
              <small>{{ t("detail.errorLabel") }}</small>
              <CopyValue
                :text="errorCopyText"
                :project-id="snapshot.config.id"
                class="block w-fit min-w-0"
              >
                <span class="block font-medium text-status-error-deep">
                  {{ errorHuman }}
                </span>
                <span
                  v-if="errorTech"
                  class="font-mono text-[11.5px] text-status-error-deep"
                >
                  {{ errorTech }}
                </span>
              </CopyValue>
            </div>
            <div class="fcell">
              <small>{{ t("detail.port") }}</small>
              <div class="fval mono">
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
            <div class="fcell">
              <small>{{ t("detail.pid") }}</small>
              <div class="fval mono">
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
            <div class="fcell">
              <small>{{ t("detail.startedAt") }}</small>
              <div class="fval mono">{{ startTime ?? "—" }}</div>
            </div>
            <div class="fcell">
              <small>{{ t("detail.uptime") }}</small>
              <div class="fval mono">{{ uptime ?? "—" }}</div>
            </div>
            <div class="fcell">
              <small>{{ t("dialog.restartLabel") }}</small>
              <div class="fval">{{ restartLabel }}</div>
            </div>
            <div v-if="snapshot.config.note" class="fcell">
              <small>{{ t("dialog.noteLabel") }}</small>
              <div class="fval">{{ snapshot.config.note }}</div>
            </div>
            <!-- 长值区（跨两列）：访问入口（纯文本点击复制 +「打开」图标尾随，
                 行为与禁用态不变）→ 启动命令 → 项目路径 -->
            <div class="fcell wide">
              <small>{{ t("detail.url") }}</small>
              <div class="fval mono">
                <span v-if="snapshot.config.url" class="flex min-w-0 items-baseline gap-1.5">
                  <CopyValue
                    :text="snapshot.config.url ?? ''"
                    :project-id="snapshot.config.id"
                    class="w-fit text-ink"
                  >
                    {{ snapshot.config.url }}
                  </CopyValue>
                  <button
                    type="button"
                    class="shrink-0 text-ink-muted transition-colors hover:text-ink disabled:pointer-events-none disabled:opacity-40"
                    :title="t('detail.tipOpenUrl')"
                    :aria-label="t('detail.tipOpenUrl')"
                    :disabled="snapshot.state.status !== 'running'"
                    @click="openUrl"
                  >
                    <ExternalLink class="h-3.5 w-3.5 shrink-0" />
                  </button>
                </span>
                <span v-else class="text-ink-muted">—</span>
              </div>
            </div>
            <div class="fcell wide">
              <small>{{ t("detail.command") }}</small>
              <div class="fval mono">
                <CopyValue
                  :text="snapshot.config.command"
                  :project-id="snapshot.config.id"
                  class="w-fit text-ink"
                >
                  {{ snapshot.config.command }}
                </CopyValue>
              </div>
            </div>
            <div class="fcell wide">
              <small>{{ t("detail.path") }}</small>
              <div class="fval mono">
                <CopyValue
                  :text="snapshot.config.path"
                  :project-id="snapshot.config.id"
                  class="w-fit text-ink"
                >
                  {{ breakablePath }}
                </CopyValue>
              </div>
            </div>
            <!-- 复合区块不硬塞：标签 chips 保持整块（wide 一格）呈现 -->
            <div
              v-if="snapshot.config.stacks?.length || snapshot.config.tags?.length"
              class="fcell wide"
            >
              <small>{{ t("detail.stacksLabel") }}</small>
              <div class="fval flex flex-wrap items-center gap-1.5">
                <!-- 技术栈徽标：每栈固定配色（v5 §6），侧栏分组与详情共用同一色 -->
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
                  class="rounded-[6px] bg-fill px-1.5 py-0.5 text-[11px] leading-[16px] text-ink-secondary"
                >
                  {{ tag }}
                </span>
              </div>
            </div>
          </div>

          <!-- 本地工具（Tools×Projects 依赖索引，fgrid 后独立区块）：该项目的
               依赖里命中全局工具清单的工具（引擎每轮扫描重算）；无命中不渲染
               （空清单是"没查到"不是"查过没有"）。行 = 名(mono) + 来源文字，
               点击经 App 跨域直达工具详情——工具域详情的反向（used_by）同一索引 -->
          <div v-if="localTools.length > 0" class="mt-6">
            <h3 class="mb-2 text-[12px] font-semibold text-ink-muted">{{ t("detail.localTools") }}</h3>
            <div class="overflow-hidden rounded-[10px] border-[0.5px] border-hairline bg-panel-bg">
              <button
                v-for="[toolKey, toolName] in localTools"
                :key="toolKey"
                type="button"
                class="focus-ring flex w-full min-w-0 cursor-pointer items-baseline gap-3 border-b-[0.5px] border-hairline px-4 py-2.5 text-left transition-colors last:border-b-0 hover:bg-fill-hover"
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

          <!-- 环境变量随基本信息（打码 + 眼睛揭示） -->
          <div class="mt-6 flex items-center justify-between gap-3">
            <h3 class="text-[12px] font-semibold text-ink-muted">
              {{ t("detail.tabEnv") }}
            </h3>
            <button
              v-if="envEntries.length > 0"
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
          <div v-if="envEntries.length === 0" class="mt-2 text-[12.5px] text-ink-muted">
            {{ t("detail.emptyEnv") }}
          </div>
          <div v-else class="divide-y divide-[0.5px] divide-hairline">
            <div
              v-for="[key, value] in envEntries"
              :key="key"
              class="grid grid-cols-[130px_1fr] items-baseline gap-5 py-[7px]"
            >
              <span class="break-all font-mono text-[11.5px] font-semibold text-ink">{{ key }}</span>
              <span class="break-all font-mono text-[11.5px] text-ink-secondary">
                {{ envMasked ? "••••••" : value }}
              </span>
            </div>
          </div>
        </section>

        <!-- 右栏：实时体检（挂载即回填引擎环，切页签销毁不丢数据） -->
        <DetailLiveRail :snapshot="snapshot" />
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
      <!-- 日志区:外包 relative 定位层,复制按钮浮在区内右上角(不随滚动) -->
      <div class="relative mt-3 flex min-h-0 flex-1">
        <div
          ref="logBody"
          role="log"
          :aria-label="t('detail.recentLogs')"
          class="log-selectable min-h-0 w-full overflow-y-auto rounded-[8px] bg-fill p-4 font-mono text-[11px] leading-relaxed select-text cursor-text"
          @scroll="onLogScroll"
        >
          <div v-for="(log, i) in matchedLogs" :key="i" class="py-[2px] pl-[63px] [text-indent:-63px]">
            <!-- 时间用普通 inline（HH:MM:SS 等宽天然定宽），inline-block 选区高度与文本行盒不一致 -->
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

      <!-- 回底浮标：暂停跟随时可见，一键恢复（与画廊日志浮岛同款语义）。
           圆形下箭头、水平居中悬于日志区中下（left/right+mx-auto 定心，
           不用 -translate-x-1/2——fade-y 过渡的 transform 会把它顶掉） -->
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
